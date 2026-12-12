use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{LauncherClip, Project};
use purloom_engine::{
    audible_errors, compile_live_with_plugin_latencies, Diagnostic, ModuleRegistry, Severity,
    Subject,
};

use super::route::model_sync;
use crate::audio::{lock, tick_position, Built, CompileFn, PlanDiagnostics, PositionFn, Reported};
use crate::export::describe;

pub type Published = Arc<Mutex<Arc<Project>>>;
pub type PluginLatencies = Arc<Mutex<BTreeMap<u64, u32>>>;

pub(crate) fn publish(published: &Published, project: &Project) -> Arc<Project> {
    std::mem::replace(&mut *lock(published), Arc::new(project.snapshot()))
}

/// Builds a live plan whose audible problems are reported when the session installs it.
pub fn live_compile(published: Published, reported: Reported, media_root: PathBuf) -> CompileFn {
    live_compile_with_plugin_latencies(published, reported, media_root, Arc::default())
}

/// Builds a live plan incorporating external hosted plugin latencies (`bus_id -> latency_frames`)
/// into mixer DAG PDC compensation.
pub fn live_compile_with_plugin_latencies(
    published: Published,
    reported: Reported,
    media_root: PathBuf,
    plugin_latencies: PluginLatencies,
) -> CompileFn {
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root, DEFAULT_BUDGET_BYTES);
    publishing(published, reported, move |project, rate| {
        store.forget_failures();
        let latencies = lock(&plugin_latencies).clone();
        let compiled =
            compile_live_with_plugin_latencies(project, &mut store, &registry, rate, &latencies)
                .map_err(|error| error.to_string())?;
        let lines = live_diagnostics(project, &compiled.diagnostics);
        let pdc_latency_frames = compiled.summary().total_latency_frames;
        let mut built: Built = compiled.plan.into();
        built.pdc_latency_frames = pdc_latency_frames;
        Ok((built, lines))
    })
}

fn live_diagnostics(project: &Project, diagnostics: &[Diagnostic]) -> Vec<String> {
    let slots = project.launcher_slots().values();
    let ids: BTreeSet<_> = slots.clone().map(LauncherClip::id).collect();
    let assets: BTreeSet<_> = slots
        .filter_map(|clip| match clip {
            LauncherClip::Audio(clip) => Some(clip.asset),
            LauncherClip::Notes(_) => None,
        })
        .collect();
    let launcher = diagnostics.iter().filter(|diagnostic| {
        diagnostic.severity == Severity::Error
            && match diagnostic.subject {
                Subject::Clip(id) => ids.contains(&id),
                Subject::Asset(id) => assets.contains(&id),
                _ => false,
            }
    });
    audible_errors(project, diagnostics)
        .into_iter()
        .chain(launcher)
        .map(|diagnostic| describe(project, diagnostic))
        .collect()
}

/// Runs `compile` on a snapshot and attaches up to eight sorted diagnostic lines for the session to report on install.
pub fn compile_published<B: Into<Built>>(
    published: Published,
    reported: Reported,
    mut compile: impl FnMut(&Project, u32) -> Result<(B, Vec<String>), String> + Send + 'static,
) -> CompileFn {
    publishing(published, reported, move |project, rate| {
        let (built, lines) = compile(project, rate)?;
        Ok((built.into(), lines))
    })
}

fn publishing(
    published: Published,
    reported: Reported,
    mut compile: impl FnMut(&Project, u32) -> Result<(Built, Vec<String>), String> + Send + 'static,
) -> CompileFn {
    Box::new(move |rate| {
        let project = Arc::clone(&lock(&published));
        let (mut built, lines) = compile(&project, rate)?;
        built.sync = Some(model_sync(Arc::clone(&published), project));
        built.diagnostics = Some(PlanDiagnostics::new(Arc::clone(&reported), lines));
        Ok(built)
    })
}

pub(crate) fn live_position(published: Published) -> PositionFn {
    Box::new(move |from, to, frame| {
        let tempo = lock(&published).tempo_map().clone();
        tick_position(tempo)(from, to, frame)
    })
}
