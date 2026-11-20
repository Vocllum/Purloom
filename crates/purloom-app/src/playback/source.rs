use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{LauncherClip, Project};
use purloom_engine::{audible_errors, compile_live, Diagnostic, ModuleRegistry, Severity, Subject};

use super::route::model_sync;
use crate::audio::{tick_position, Built, CompileFn, PositionFn};
use crate::export::describe;

const LISTED: usize = 7;

pub type Published = Arc<Mutex<Arc<Project>>>;
pub type Reported = Arc<Mutex<Vec<String>>>;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn publish(published: &Published, project: &Project) -> Arc<Project> {
    std::mem::replace(&mut *lock(published), Arc::new(project.snapshot()))
}

/// Compiles the published project; audible problems go to `reported`, not to an error.
pub fn live_compile(published: Published, reported: Reported, media_root: PathBuf) -> CompileFn {
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root, DEFAULT_BUDGET_BYTES);
    publishing(published, reported, move |project, rate| {
        store.forget_failures();
        let compiled = compile_live(project, &mut store, &registry, rate)
            .map_err(|error| error.to_string())?;
        let lines = live_diagnostics(project, &compiled.diagnostics);
        Ok((compiled.plan.into(), lines))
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

/// Runs `compile` on the published project without holding its lock and reports its lines, sorted and cut to eight.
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
        let (mut built, mut lines) = compile(&project, rate)?;
        built.sync = Some(model_sync(Arc::clone(&published), project));
        lines.sort();
        lines.dedup();
        if lines.len() > LISTED + 1 {
            let more = lines.len() - LISTED;
            lines.truncate(LISTED);
            lines.push(format!("{more} more problems are not listed"));
        }
        *lock(&reported) = lines;
        Ok(built)
    })
}

pub(crate) fn live_position(published: Published) -> PositionFn {
    Box::new(move |from, to, frame| {
        let tempo = lock(&published).tempo_map().clone();
        tick_position(tempo)(from, to, frame)
    })
}
