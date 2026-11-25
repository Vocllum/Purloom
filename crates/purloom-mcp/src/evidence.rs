use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use purloom_app::render_workbench;
use purloom_app::studio::Services;
use purloom_audio_io::{needed_bytes, AssetStore, OutputFormat};
use purloom_core::{AssetId, Device, Project, MAX_TIME};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    audible_errors, export_project, ExportError, ExportRange, ExportRate, ExportSettings,
    EXPORT_RATES,
};
use purloom_gfx::rasterize;
use serde_json::{json, Value};

use crate::session::snapshot_workbench;
use crate::sha256::digest;
use crate::wav::{BoundedWav, Stop, CHANNELS};

pub(crate) const ASSET_BUDGET: u64 = 64 * 1024 * 1024;
pub(crate) const DEFAULT_RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Error(pub(crate) &'static str, pub(crate) &'static str);

pub(crate) const CANCELLED: Error = Error("CANCELLED", "The evidence job was cancelled");
pub(crate) const LIMIT: Error = Error(
    "LIMIT_EXCEEDED",
    "The evidence job exceeds a resource limit",
);
pub(crate) const INVALID_RANGE: Error =
    Error("INVALID_RANGE", "Expected 0 <= start < end <= MAX_TIME");

pub(crate) struct Artifact {
    pub(crate) bytes: Vec<u8>,
    pub(crate) fields: Value,
    pub(crate) fault: Option<Error>,
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Acquire) {
        Err(CANCELLED)
    } else {
        Ok(())
    }
}

pub(crate) fn check_range(range: &ExportRange) -> Result<(), Error> {
    if let ExportRange::Ticks(ticks) = range {
        if ticks.start.0 < 0 || ticks.start >= ticks.end || ticks.end.0 > MAX_TIME {
            return Err(INVALID_RANGE);
        }
    }
    Ok(())
}

pub(crate) fn render(
    project: &Project,
    media: PathBuf,
    settings: &ExportSettings,
    cancel: &AtomicBool,
) -> Result<Artifact, Error> {
    check_range(&settings.range)?;
    check_cancel(cancel)?;
    let ExportRate::Hz(rate) = settings.rate else {
        return Err(Error("INVALID_RATE", "An explicit export rate is required"));
    };
    if !EXPORT_RATES.contains(&rate) {
        return Err(Error(
            "INVALID_RATE",
            "The rate is not supported for export",
        ));
    }
    if asset_bytes(project, rate) > ASSET_BUDGET {
        return Err(LIMIT);
    }
    let mut store = AssetStore::new(media, ASSET_BUDGET);
    let mut writer = BoundedWav::new(Vec::new(), cancel, rate, settings.format);
    let report = export_project(
        project,
        &mut store,
        &ModuleRegistry::builtin(),
        DEFAULT_RATE,
        settings,
        &mut writer,
    )
    .map_err(export_error)?;
    let (bytes, receipt) = writer.finish().map_err(stop_error)?;
    check_cancel(cancel)?;
    let audible = audible_errors(project, &report.diagnostics).len();
    let fault = if audible != 0 {
        Some(Error(
            "AUDIBLE_ERRORS",
            "The export contains audible errors",
        ))
    } else if report.sanitized != 0 {
        Some(Error(
            "SANITIZED",
            "The export sanitized non-finite samples",
        ))
    } else {
        None
    };
    let diagnostics = report
        .diagnostics
        .iter()
        .map(|diagnostic| {
            json!({
                "severity": format!("{:?}", diagnostic.severity),
                "subject": format!("{:?}", diagnostic.subject),
                "kind": format!("{:?}", diagnostic.kind)
            })
        })
        .collect::<Vec<_>>();
    Ok(Artifact {
        bytes,
        fault,
        fields: json!({
            "rate": report.rate, "frames": report.frames, "channels": CHANNELS,
            "peak": report.peak, "clipped": report.clipped, "sanitized": report.sanitized,
            "audible_errors": audible, "diagnostics": diagnostics,
            "bytes": receipt.bytes, "sha256": receipt.sha256
        }),
    })
}

fn asset_bytes(project: &Project, rate: u32) -> u64 {
    let mut ids = project
        .clips()
        .values()
        .map(|clip| clip.asset)
        .collect::<BTreeSet<_>>();
    for track in project.tracks() {
        collect_device_assets(&track.devices, &mut ids);
    }
    let mut estimates = BTreeMap::<String, u64>::new();
    for asset in ids.into_iter().filter_map(|id| project.assets().get(&id)) {
        let estimate = estimates
            .entry(asset.content_hash.to_ascii_lowercase())
            .or_default();
        *estimate = (*estimate).max(needed_bytes(asset, rate));
    }
    estimates.into_values().fold(0, u64::saturating_add)
}

fn collect_device_assets(devices: &[Device], ids: &mut BTreeSet<AssetId>) {
    for device in devices.iter().filter(|device| device.enabled) {
        ids.extend(device.assets.values().copied());
        if let Some(suite) = device.inner.as_ref() {
            collect_device_assets(&suite.nodes, ids);
        }
    }
}

fn stop_error(error: Stop) -> Error {
    match error {
        Stop::Cancelled => CANCELLED,
        Stop::Limit => LIMIT,
        Stop::InvalidWav => Error("INVALID_WAV", "The export engine produced an invalid WAV"),
    }
}

fn export_error(error: ExportError) -> Error {
    match error {
        ExportError::NothingToExport => Error(
            "NOTHING_TO_EXPORT",
            "No frames are available in the requested range",
        ),
        ExportError::TooLarge => LIMIT,
        ExportError::Rate(_) => Error("INVALID_RATE", "The rate is not supported for export"),
        ExportError::Io(error) => error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Stop>())
            .copied()
            .map_or(
                Error("EXPORT_FAILED", "The export engine failed to write the WAV"),
                stop_error,
            ),
        ExportError::Compile(_) => Error(
            "EXPORT_FAILED",
            "The export engine could not compile the project",
        ),
    }
}

pub(crate) fn default_settings() -> ExportSettings {
    ExportSettings {
        rate: ExportRate::Hz(DEFAULT_RATE),
        format: OutputFormat::Pcm24,
        dither: None,
        range: ExportRange::Arrangement,
        tail: purloom_engine::Tail::Auto,
    }
}

pub(crate) fn snapshot(
    project: Project,
    width: u32,
    height: u32,
    services: fn() -> Services,
    cancel: &AtomicBool,
) -> Result<Artifact, Error> {
    check_cancel(cancel)?;
    let mut workbench = snapshot_workbench(project, services);
    let scene = render_workbench(&mut workbench, width, height, 1.0);
    check_cancel(cancel)?;
    let failure = Error("SNAPSHOT_FAILED", "The workbench could not render a PNG");
    let image = rasterize(&scene).map_err(|_| failure)?;
    let bytes = image.encode_png().map_err(|_| failure)?;
    let fields = json!({"width": image.width(), "height": image.height(), "bytes": bytes.len(), "sha256": digest(&bytes)});
    check_cancel(cancel)?;
    Ok(Artifact {
        bytes,
        fields,
        fault: None,
    })
}
