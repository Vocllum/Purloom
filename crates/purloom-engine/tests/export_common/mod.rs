#![allow(dead_code)]

use std::io::{self, Write};

use purloom_audio_io::{AssetStore, OutputFormat, WavReader, WavSpec};
use purloom_core::Project;
use purloom_devices::{
    Curve, ModuleEntry, ModuleRegistry, ParameterDefinition, ParameterId, ParameterSet,
    ParameterSpec, StereoEffect, Unit,
};
use purloom_engine::{
    export_project, export_project_with_edge_fade, ExportError, ExportReport, ExportSettings,
};

use super::compile_common::{Studio, BUDGET};

pub const RATE: u32 = 48_000;

struct HardClip {
    limit: f32,
}

impl StereoEffect for HardClip {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample = sample.clamp(-self.limit, self.limit);
        }
    }
}

pub fn registry() -> ModuleRegistry {
    let parameters = ParameterSet::new(vec![ParameterDefinition::new(
        ParameterId::new("threshold").unwrap(),
        "threshold",
        Unit::Unitless,
        ParameterSpec::new(0.01, 1.0, 0.5, Curve::Linear, true).unwrap(),
    )
    .unwrap()])
    .unwrap();
    let mut registry = ModuleRegistry::builtin();
    registry
        .register(ModuleEntry {
            kind: "test.clip",
            version: 1,
            parameters,
            build: |values, _| {
                Box::new(HardClip {
                    limit: values.first().copied().unwrap_or(0.5),
                })
            },
        })
        .unwrap();
    registry
}

pub fn float_settings() -> ExportSettings {
    ExportSettings {
        format: OutputFormat::Float32,
        ..ExportSettings::default()
    }
}

pub fn noise(samples: usize, seed: u32) -> Vec<f32> {
    (0..samples as u32)
        .map(|index| {
            let mixed = index
                .wrapping_mul(2_654_435_761)
                .wrapping_add(seed.wrapping_mul(40_503));
            (mixed >> 22) as f32 / 1_024.0 - 0.5
        })
        .collect()
}

pub fn export_into(
    project: &Project,
    store: &mut AssetStore,
    engine_rate: u32,
    settings: &ExportSettings,
    out: &mut Vec<u8>,
) -> Result<ExportReport, ExportError> {
    export_project_with_edge_fade(project, store, &registry(), engine_rate, settings, 0.0, out)
}

pub fn export_faded_ok(
    studio: &Studio,
    engine_rate: u32,
    settings: &ExportSettings,
) -> (Vec<u8>, ExportReport) {
    let mut bytes = Vec::new();
    let report = export_project(
        &studio.project,
        &mut studio.store(BUDGET),
        &registry(),
        engine_rate,
        settings,
        &mut bytes,
    )
    .unwrap();
    (bytes, report)
}

pub struct Capped {
    written: usize,
    limit: usize,
}

impl Capped {
    pub fn new(limit: usize) -> Self {
        Self { written: 0, limit }
    }
}

impl Write for Capped {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.written += buf.len();
        if self.written > self.limit {
            return Err(io::Error::other("the capped sink is full"));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn export_with(
    project: &Project,
    store: &mut AssetStore,
    engine_rate: u32,
    settings: &ExportSettings,
) -> Result<(Vec<u8>, ExportReport), ExportError> {
    let mut bytes = Vec::new();
    let report = export_into(project, store, engine_rate, settings, &mut bytes)?;
    Ok((bytes, report))
}

pub fn export(
    studio: &Studio,
    engine_rate: u32,
    settings: &ExportSettings,
) -> Result<(Vec<u8>, ExportReport), ExportError> {
    export_with(
        &studio.project,
        &mut studio.store(BUDGET),
        engine_rate,
        settings,
    )
}

pub fn export_ok(
    studio: &Studio,
    engine_rate: u32,
    settings: &ExportSettings,
) -> (Vec<u8>, ExportReport) {
    export(studio, engine_rate, settings).unwrap()
}

pub fn decode(bytes: &[u8]) -> (WavSpec, Vec<f32>) {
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

pub fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

pub fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

pub fn header_len(format: OutputFormat) -> usize {
    match format {
        OutputFormat::Float32 => 58,
        OutputFormat::Pcm16 | OutputFormat::Pcm24 => 44,
    }
}

pub fn frame_bytes(format: OutputFormat) -> usize {
    match format {
        OutputFormat::Pcm16 => 4,
        OutputFormat::Pcm24 => 6,
        OutputFormat::Float32 => 8,
    }
}
