use std::borrow::Cow;

use crate::modulator::CONTROL_FRAMES;
use crate::{
    Curve, DescriptionError, Dir, Domain, ModuleDescription, ModuleEntry, Normalized, ParameterId,
    ParameterSet, PortDesc, ScopeCap, Unit, MAX_MODULE_PORTS,
};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
const SUBNORMAL_FLOOR: f32 = 1e-30;

fn clean_f32(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < SUBNORMAL_FLOOR {
        0.0
    } else {
        value
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalDomain {
    Audio,
    ControlUnipolar,
    ControlBipolar,
    ScalarUnclamped,
    Event,
}

impl SignalDomain {
    pub fn is_bounded(self) -> bool {
        matches!(self, Self::ControlUnipolar | Self::ControlBipolar)
    }

    pub fn bounds(self) -> Option<(f32, f32)> {
        match self {
            Self::ControlUnipolar => Some((0.0, 1.0)),
            Self::ControlBipolar => Some((-1.0, 1.0)),
            Self::Audio | Self::ScalarUnclamped | Self::Event => None,
        }
    }

    pub fn sanitize(self, value: f32) -> f32 {
        let value = clean_f32(value);
        match self.bounds() {
            Some((min, max)) => clean_f32(value.clamp(min, max)),
            None => value,
        }
    }

    pub fn from_port(port: &PortDesc) -> Self {
        match port.domain {
            Domain::Audio => Self::Audio,
            Domain::Event => Self::Event,
            Domain::Control => Self::from_unit(port.unit),
        }
    }

    pub fn from_unit(unit: Unit) -> Self {
        match unit {
            Unit::Bipolar => Self::ControlBipolar,
            Unit::Any => Self::ScalarUnclamped,
            _ => Self::ControlUnipolar,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalUnit {
    Unitless,
    Hertz,
    Seconds,
    Decibels,
    Percent,
    Ratio,
    Semitones,
    Bipolar,
    Beats,
    Normalized,
    Unbounded,
}

impl From<Unit> for SignalUnit {
    fn from(unit: Unit) -> Self {
        match unit {
            Unit::Unitless => Self::Unitless,
            Unit::Hertz => Self::Hertz,
            Unit::Seconds => Self::Seconds,
            Unit::Decibels => Self::Decibels,
            Unit::Percent => Self::Percent,
            Unit::Ratio => Self::Ratio,
            Unit::Semitones => Self::Semitones,
            Unit::Bipolar => Self::Bipolar,
            Unit::Beats => Self::Beats,
            Unit::Any => Self::Unbounded,
        }
    }
}

impl SignalUnit {
    pub fn to_unit(self) -> Unit {
        match self {
            Self::Unitless => Unit::Unitless,
            Self::Hertz => Unit::Hertz,
            Self::Seconds => Unit::Seconds,
            Self::Decibels => Unit::Decibels,
            Self::Percent => Unit::Percent,
            Self::Ratio => Unit::Ratio,
            Self::Semitones => Unit::Semitones,
            Self::Bipolar => Unit::Bipolar,
            Self::Beats => Unit::Beats,
            Self::Normalized => Unit::Ratio,
            Self::Unbounded => Unit::Any,
        }
    }

    pub fn is_dimensionless(self) -> bool {
        matches!(
            self,
            Self::Unitless | Self::Bipolar | Self::Normalized | Self::Unbounded
        )
    }

    pub fn is_compatible_with(self, other: Self) -> bool {
        self == other || self.is_dimensionless() || other.is_dimensionless()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryPolicy {
    Clamp,
    Wrap,
    Fold,
}

impl BoundaryPolicy {
    pub fn apply(self, value: f32) -> Normalized {
        if !value.is_finite() {
            return Normalized::ZERO;
        }
        self.apply_f64(f64::from(value))
    }

    pub(crate) fn apply_f64(self, value: f64) -> Normalized {
        if !value.is_finite() {
            return Normalized::ZERO;
        }
        match self {
            Self::Clamp => Normalized::from_f64(value),
            Self::Wrap => Normalized::from_f64(value.rem_euclid(1.0)),
            Self::Fold => {
                let phase = value.rem_euclid(2.0);
                let folded = if phase <= 1.0 { phase } else { 2.0 - phase };
                Normalized::from_f64(folded)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferCurve {
    Linear,
    Abs,
    OneMinusAbs,
    Cubic,
    PositiveHalf,
    NegativeHalf,
}

impl TransferCurve {
    pub fn apply(self, value: f32) -> f32 {
        if !value.is_finite() {
            return 0.0;
        }
        let result = match self {
            Self::Linear => value,
            Self::Abs => value.abs(),
            Self::OneMinusAbs => 1.0 - value.abs(),
            Self::Cubic => value * value * value,
            Self::PositiveHalf => value.max(0.0),
            Self::NegativeHalf => value.min(0.0),
        };
        clean_f32(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceAggregation {
    MeanContributing,
    Sum,
    Max,
    Min,
    LatestVoice,
}

pub fn aggregate_voices(policy: VoiceAggregation, active_values: &[f32]) -> f32 {
    if active_values.is_empty() {
        return 0.0;
    }
    if active_values.len() == 1 {
        return clean_f32(active_values[0]);
    }
    let result = match policy {
        VoiceAggregation::MeanContributing => {
            let sum: f64 = active_values.iter().map(|&v| f64::from(clean_f32(v))).sum();
            (sum / active_values.len() as f64) as f32
        }
        VoiceAggregation::Sum => active_values
            .iter()
            .map(|&v| f64::from(clean_f32(v)))
            .sum::<f64>() as f32,
        VoiceAggregation::Max => active_values
            .iter()
            .map(|&v| clean_f32(v))
            .fold(f32::NEG_INFINITY, f32::max),
        VoiceAggregation::Min => active_values
            .iter()
            .map(|&v| clean_f32(v))
            .fold(f32::INFINITY, f32::min),
        VoiceAggregation::LatestVoice => clean_f32(*active_values.last().unwrap_or(&0.0)),
    };
    clean_f32(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateCapability {
    ControlRate,
    AudioRate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalRate {
    ControlBlock,
    AudioRate,
}

impl From<RateCapability> for SignalRate {
    fn from(rate: RateCapability) -> Self {
        match rate {
            RateCapability::ControlRate => Self::ControlBlock,
            RateCapability::AudioRate => Self::AudioRate,
        }
    }
}

impl From<SignalRate> for RateCapability {
    fn from(rate: SignalRate) -> Self {
        match rate {
            SignalRate::ControlBlock => Self::ControlRate,
            SignalRate::AudioRate => Self::AudioRate,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModTier {
    Constant,
    BlockSlope,
    AudioBuffer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleOrigin {
    BuiltinModule,
    LegacyEffect,
    ModulatorWrapper,
    Plugin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleVersionId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackDomain {
    BlockCut { period_frames: u32 },
    SampleCut { scc_id: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedbackPair {
    pub write_id: u32,
    pub read_id: u32,
    pub domain: FeedbackDomain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortSchema {
    pub desc: PortDesc,
    pub signal_domain: SignalDomain,
    pub signal_unit: SignalUnit,
    pub rate: RateCapability,
    pub signal_rate: SignalRate,
    pub audio_rate_modulatable: bool,
}

impl PortSchema {
    pub fn from_desc(desc: &PortDesc) -> Self {
        let rate = match desc.domain {
            Domain::Audio => RateCapability::AudioRate,
            Domain::Control | Domain::Event => RateCapability::ControlRate,
        };
        Self {
            desc: desc.clone(),
            signal_domain: SignalDomain::from_port(desc),
            signal_unit: SignalUnit::from(desc.unit),
            rate,
            signal_rate: SignalRate::from(rate),
            audio_rate_modulatable: desc.domain == Domain::Audio && desc.dir == Dir::In,
        }
    }

    pub fn with_signal_domain(mut self, signal_domain: SignalDomain) -> Self {
        self.signal_domain = signal_domain;
        self
    }

    pub fn with_signal_unit(mut self, signal_unit: SignalUnit) -> Self {
        self.signal_unit = signal_unit;
        self
    }

    pub fn with_rate(mut self, rate: RateCapability) -> Self {
        self.rate = rate;
        self.signal_rate = SignalRate::from(rate);
        self
    }

    pub fn with_signal_rate(mut self, signal_rate: SignalRate) -> Self {
        self.signal_rate = signal_rate;
        self.rate = RateCapability::from(signal_rate);
        self
    }

    pub fn with_audio_rate_modulatable(mut self, audio_rate_modulatable: bool) -> Self {
        self.audio_rate_modulatable = audio_rate_modulatable;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleDescriptor {
    pub kind: Cow<'static, str>,
    pub version: u32,
    pub version_id: ModuleVersionId,
    pub origin: ModuleOrigin,
    pub scope: ScopeCap,
    pub rate: RateCapability,
    pub latency_samples: u32,
    pub feedback_domain: Option<FeedbackDomain>,
    pub cost: u32,
    pub state_bytes: u32,
    pub ports: Box<[PortSchema]>,
    pub params: ParameterSet,
    pub asset_slots: Box<[Cow<'static, str>]>,
    pub note_range: Option<[Cow<'static, str>; 2]>,
}

impl ModuleDescriptor {
    pub fn latency_samples(&self) -> u32 {
        self.latency_samples
    }

    pub fn rate(&self) -> RateCapability {
        self.rate
    }

    pub fn version_id(&self) -> ModuleVersionId {
        self.version_id
    }

    pub fn is_cycle_cut(&self) -> bool {
        self.feedback_domain.is_some()
    }

    pub fn feedback_domain(&self) -> Option<FeedbackDomain> {
        self.feedback_domain
    }

    pub fn with_feedback_domain(mut self, domain: Option<FeedbackDomain>) -> Self {
        self.feedback_domain = domain;
        self.version_id = compute_version_id(&self);
        self
    }

    pub fn port(&self, id: &str) -> Option<PortSchema> {
        if let Some(port) = self.ports.iter().find(|port| port.desc.id.as_str() == id) {
            return Some(port.clone());
        }
        let definition = self.params.get(id)?;
        let desc = PortDesc {
            id: definition.id().clone(),
            name: definition.name().into(),
            domain: Domain::Control,
            dir: Dir::In,
            unit: definition.unit(),
            channels: 1,
            fallback: false,
        };
        let mut schema = PortSchema::from_desc(&desc);
        if matches!(self.kind.as_ref(), "purloom.math" | "purloom.audio-math") {
            schema = schema
                .with_signal_domain(SignalDomain::ScalarUnclamped)
                .with_signal_unit(SignalUnit::Unbounded);
        }
        if is_audio_rate_modulatable_key(self.kind.as_ref(), id) {
            schema = schema.with_audio_rate_modulatable(true);
        }
        Some(schema)
    }

    pub fn from_description(desc: &ModuleDescription, origin: ModuleOrigin) -> Self {
        let rate = desc.rate_capability();
        let feedback_domain = if desc.kind == "purloom.feedback_delay" {
            Some(FeedbackDomain::BlockCut {
                period_frames: CONTROL_FRAMES,
            })
        } else {
            None
        };
        let ports: Box<[PortSchema]> = desc
            .ports
            .iter()
            .map(|port| enrich_builtin_port(desc.kind, port))
            .collect();
        let asset_slots: Box<[Cow<'static, str>]> = desc
            .asset_slots
            .iter()
            .map(|&slot| Cow::Borrowed(slot))
            .collect();
        let note_range = desc
            .note_range
            .map(|[low, high]| [Cow::Borrowed(low), Cow::Borrowed(high)]);

        let mut descriptor = Self {
            kind: Cow::Borrowed(desc.kind),
            version: desc.version,
            version_id: ModuleVersionId(0),
            origin,
            scope: desc.caps.scope,
            rate,
            latency_samples: desc.caps.latency_frames,
            feedback_domain,
            cost: desc.caps.cost,
            state_bytes: desc.caps.state_bytes,
            ports,
            params: desc.params.clone(),
            asset_slots,
            note_range,
        };
        descriptor.version_id = compute_version_id(&descriptor);
        descriptor
    }

    pub fn from_entry(entry: &ModuleEntry) -> Self {
        let make_port = |id: &str, name: &str, dir: Dir| PortDesc {
            id: ParameterId::new(id).expect("valid static port id"),
            name: name.into(),
            domain: Domain::Audio,
            dir,
            unit: Unit::Unitless,
            channels: 2,
            fallback: false,
        };
        let ports = vec![
            PortSchema::from_desc(&make_port("in", "Input", Dir::In)),
            PortSchema::from_desc(&make_port("out", "Output", Dir::Out)),
        ]
        .into_boxed_slice();
        let mut descriptor = Self {
            kind: Cow::Borrowed(entry.kind),
            version: entry.version,
            version_id: ModuleVersionId(0),
            origin: ModuleOrigin::LegacyEffect,
            scope: ScopeCap::Either,
            rate: RateCapability::AudioRate,
            latency_samples: 0,
            feedback_domain: None,
            cost: 1,
            state_bytes: 0,
            ports,
            params: entry.parameters.clone(),
            asset_slots: Box::new([]),
            note_range: None,
        };
        descriptor.version_id = compute_version_id(&descriptor);
        descriptor
    }

    pub fn new_plugin(
        kind: impl Into<Cow<'static, str>>,
        version: u32,
        scope: ScopeCap,
        rate: RateCapability,
        latency_samples: u32,
        ports: Vec<PortSchema>,
        params: ParameterSet,
    ) -> Result<Self, DescriptionError> {
        validate_port_schemas(&ports, &params)?;
        let mut descriptor = Self {
            kind: kind.into(),
            version,
            version_id: ModuleVersionId(0),
            origin: ModuleOrigin::Plugin,
            scope,
            rate,
            latency_samples,
            feedback_domain: None,
            cost: 1,
            state_bytes: 0,
            ports: ports.into_boxed_slice(),
            params,
            asset_slots: Box::new([]),
            note_range: None,
        };
        descriptor.version_id = compute_version_id(&descriptor);
        Ok(descriptor)
    }
}

fn validate_port_schemas(
    ports: &[PortSchema],
    params: &ParameterSet,
) -> Result<(), DescriptionError> {
    if ports.len() > MAX_MODULE_PORTS {
        return Err(DescriptionError::TooManyPorts);
    }
    for (index, port) in ports.iter().enumerate() {
        let desc = &port.desc;
        if !desc.has_valid_channels() {
            return Err(DescriptionError::Channels);
        }
        if ports[..index].iter().any(|other| other.desc.id == desc.id) {
            return Err(DescriptionError::DuplicatePort);
        }
        let shares_key = params.get(desc.id.as_str()).is_some();
        if desc.fallback && (desc.dir != Dir::In || desc.domain == Domain::Event || !shares_key) {
            return Err(DescriptionError::BadFallback);
        }
        if shares_key && !desc.fallback {
            return Err(DescriptionError::KeyClash);
        }
    }
    Ok(())
}

fn is_audio_rate_modulatable_key(kind: &str, key: &str) -> bool {
    matches!(
        (kind, key),
        ("purloom.lowpass", "cutoff")
            | ("purloom.osc", "pitch")
            | ("purloom.vca", "gain")
            | ("purloom.adsr", "gate")
            | ("purloom.audio-math", "a" | "b")
    )
}

fn enrich_builtin_port(kind: &str, port: &PortDesc) -> PortSchema {
    let mut schema = PortSchema::from_desc(port);
    let key = port.id.as_str();
    match (kind, key) {
        ("purloom.lfo" | "purloom.random" | "purloom.macro", "out") => {
            schema = schema
                .with_signal_domain(SignalDomain::ControlBipolar)
                .with_signal_unit(SignalUnit::Bipolar);
        }
        ("purloom.step" | "purloom.follower", "out") => {
            schema = schema.with_signal_domain(SignalDomain::ControlUnipolar);
        }
        ("purloom.math", "a" | "b" | "out") => {
            schema = schema
                .with_signal_domain(SignalDomain::ScalarUnclamped)
                .with_signal_unit(SignalUnit::Unbounded);
        }
        ("purloom.audio-math", "a" | "b" | "out") => {
            schema = schema
                .with_signal_domain(SignalDomain::Audio)
                .with_signal_unit(SignalUnit::Unbounded)
                .with_rate(RateCapability::AudioRate);
            if port.dir == Dir::In {
                schema = schema.with_audio_rate_modulatable(true);
            }
        }
        ("purloom.feedback_delay", "in" | "out") => {
            schema = schema
                .with_signal_domain(SignalDomain::Audio)
                .with_rate(RateCapability::AudioRate);
        }
        _ => {}
    }
    if port.dir == Dir::In && is_audio_rate_modulatable_key(kind, key) {
        schema = schema.with_audio_rate_modulatable(true);
    }
    schema
}

struct Fnv1a(u64);

impl Fnv1a {
    fn new() -> Self {
        Self(FNV_OFFSET)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u16(&mut self, v: u16) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_f32(&mut self, v: f32) {
        self.write_bytes(&v.to_bits().to_le_bytes());
    }

    fn write_str(&mut self, s: &str) {
        self.write_u32(s.len() as u32);
        self.write_bytes(s.as_bytes());
    }
}

fn compute_version_id(desc: &ModuleDescriptor) -> ModuleVersionId {
    let mut h = Fnv1a::new();
    h.write_str(desc.kind.as_ref());
    h.write_u32(desc.version);
    h.write_u8(match desc.origin {
        ModuleOrigin::BuiltinModule => 0,
        ModuleOrigin::LegacyEffect => 1,
        ModuleOrigin::ModulatorWrapper => 2,
        ModuleOrigin::Plugin => 3,
    });
    h.write_u8(match desc.scope {
        ScopeCap::Global => 0,
        ScopeCap::Voice => 1,
        ScopeCap::Either => 2,
        ScopeCap::Reduce => 3,
    });
    h.write_u8(match desc.rate {
        RateCapability::ControlRate => 0,
        RateCapability::AudioRate => 1,
    });
    h.write_u32(desc.latency_samples);
    match desc.feedback_domain {
        None => h.write_u8(0),
        Some(FeedbackDomain::BlockCut { period_frames }) => {
            h.write_u8(1);
            h.write_u32(period_frames);
        }
        Some(FeedbackDomain::SampleCut { scc_id }) => {
            h.write_u8(2);
            h.write_u16(scc_id);
        }
    }
    h.write_u32(desc.cost);
    h.write_u32(desc.state_bytes);

    h.write_u32(desc.ports.len() as u32);
    for port in &desc.ports {
        h.write_str(port.desc.id.as_str());
        h.write_str(&port.desc.name);
        h.write_u8(match port.desc.domain {
            Domain::Audio => 0,
            Domain::Control => 1,
            Domain::Event => 2,
        });
        h.write_u8(match port.desc.dir {
            Dir::In => 0,
            Dir::Out => 1,
        });
        h.write_u8(unit_tag(port.desc.unit));
        h.write_u8(port.desc.channels);
        h.write_u8(u8::from(port.desc.fallback));
        h.write_u8(match port.signal_domain {
            SignalDomain::Audio => 0,
            SignalDomain::ControlUnipolar => 1,
            SignalDomain::ControlBipolar => 2,
            SignalDomain::ScalarUnclamped => 3,
            SignalDomain::Event => 4,
        });
        h.write_u8(match port.signal_unit {
            SignalUnit::Unitless => 0,
            SignalUnit::Hertz => 1,
            SignalUnit::Seconds => 2,
            SignalUnit::Decibels => 3,
            SignalUnit::Percent => 4,
            SignalUnit::Ratio => 5,
            SignalUnit::Semitones => 6,
            SignalUnit::Bipolar => 7,
            SignalUnit::Beats => 8,
            SignalUnit::Normalized => 9,
            SignalUnit::Unbounded => 10,
        });
        h.write_u8(match port.rate {
            RateCapability::ControlRate => 0,
            RateCapability::AudioRate => 1,
        });
        h.write_u8(match port.signal_rate {
            SignalRate::ControlBlock => 0,
            SignalRate::AudioRate => 1,
        });
        h.write_u8(u8::from(port.audio_rate_modulatable));
    }

    let defs = desc.params.definitions();
    h.write_u32(defs.len() as u32);
    for param in defs {
        h.write_str(param.id().as_str());
        h.write_str(param.name());
        h.write_u8(unit_tag(param.unit()));
        let spec = param.spec();
        h.write_f32(spec.min());
        h.write_f32(spec.max());
        h.write_f32(spec.default_value());
        match spec.curve() {
            Curve::Linear => h.write_u8(0),
            Curve::Exponential => h.write_u8(1),
            Curve::Stepped { levels } => {
                h.write_u8(2);
                h.write_u16(levels);
            }
        }
        h.write_u8(u8::from(spec.is_modulatable()));
        h.write_u8(u8::from(param.is_live()));
    }

    h.write_u32(desc.asset_slots.len() as u32);
    for slot in &desc.asset_slots {
        h.write_str(slot.as_ref());
    }
    match &desc.note_range {
        None => h.write_u8(0),
        Some([low, high]) => {
            h.write_u8(1);
            h.write_str(low.as_ref());
            h.write_str(high.as_ref());
        }
    }

    ModuleVersionId(h.0)
}

fn unit_tag(unit: Unit) -> u8 {
    match unit {
        Unit::Unitless => 0,
        Unit::Hertz => 1,
        Unit::Seconds => 2,
        Unit::Decibels => 3,
        Unit::Percent => 4,
        Unit::Ratio => 5,
        Unit::Semitones => 6,
        Unit::Bipolar => 7,
        Unit::Beats => 8,
        Unit::Any => 9,
    }
}
