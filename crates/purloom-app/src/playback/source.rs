use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{LauncherClip, Project};
use purloom_engine::{
    audible_errors, compile_live_with_insert_layout, Diagnostic, ModuleRegistry, Severity, Subject,
};

use super::route::model_sync;
use crate::audio::{lock, tick_position, Built, CompileFn, PlanDiagnostics, PositionFn, Reported};
use crate::export::describe;

pub type Published = Arc<Mutex<Arc<Project>>>;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct InsertLayout {
    pub(super) latencies: BTreeMap<u64, u32>,
    pub(super) note_inputs: BTreeSet<u64>,
}

pub(crate) fn publish(published: &Published, project: &Project) -> Arc<Project> {
    std::mem::replace(&mut *lock(published), Arc::new(project.snapshot()))
}

/// Builds a live plan whose audible problems are reported when the session installs it.
pub fn live_compile(published: Published, reported: Reported, media_root: PathBuf) -> CompileFn {
    live_compile_with_insert_layout(published, reported, media_root, Arc::default())
}

pub(super) fn live_compile_with_insert_layout(
    published: Published,
    reported: Reported,
    media_root: PathBuf,
    insert_layout: Arc<Mutex<InsertLayout>>,
) -> CompileFn {
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root, DEFAULT_BUDGET_BYTES);
    publishing(published, reported, move |project, rate| {
        store.forget_failures();
        let layout = lock(&insert_layout).clone();
        let compiled = compile_live_with_insert_layout(
            project,
            &mut store,
            &registry,
            rate,
            &layout.latencies,
            &layout.note_inputs,
        )
        .map_err(|error| error.to_string())?;
        let mut lines = live_diagnostics(project, &compiled.diagnostics);
        if !compiled.plan.monitor_click_available() {
            lines.insert(
                0,
                "节拍器监听已停用：延迟补偿所需内存超出预算。工程音频不受影响。".to_owned(),
            );
        }
        if !compiled.plan.monitor_cue_available() {
            lines.insert(
                0,
                "轨道预听已停用：延迟补偿所需内存超出预算。主输出和素材试听不受影响。".to_owned(),
            );
        }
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
