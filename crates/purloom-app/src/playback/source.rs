use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use purloom_audio_io::{AssetFailure, AssetStore, StretchFailure, DEFAULT_BUDGET_BYTES};
use purloom_core::{AssetId, LauncherClip, Project, WarpStretchMode};
use purloom_engine::{
    audible_errors, compile_live_with_insert_layout, Compiled, Diagnostic, DiagnosticKind,
    ModuleRegistry, Severity, Subject,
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

pub(super) type AuditionGuard = Arc<Mutex<Option<Audition>>>;
pub(super) type Preview<'a> = (&'a Project, u64);

pub(super) struct Audition {
    preview: Weak<Project>,
    committed: Arc<Project>,
    pub(super) token: u64,
    refusal: Option<(Option<u32>, String, bool)>,
}

impl Audition {
    fn matches(&self, project: &Arc<Project>) -> bool {
        std::ptr::eq(self.preview.as_ptr(), Arc::as_ptr(project))
    }
}

pub(super) fn publish(
    published: &Published,
    auditions: &AuditionGuard,
    project: &Project,
    preview: Option<Preview<'_>>,
) -> Arc<Project> {
    let snapshot = Arc::new(project.snapshot());
    let audition = preview.map(|(committed, token)| Audition {
        preview: Arc::downgrade(&snapshot),
        committed: Arc::new(committed.snapshot()),
        token,
        refusal: None,
    });
    let mut current = lock(published);
    *lock(auditions) = audition;
    std::mem::replace(&mut *current, snapshot)
}

fn record_refusal(
    published: &Published,
    auditions: &AuditionGuard,
    preview: &Arc<Project>,
    failed_rate: Option<u32>,
    reason: String,
    retry: bool,
) {
    let current = lock(published);
    let mut pending = lock(auditions);
    if Arc::ptr_eq(&current, preview) {
        if let Some(audition) = pending.as_mut().filter(|x| x.matches(preview)) {
            if failed_rate.is_none() || !matches!(audition.refusal, Some((None, ..))) {
                audition.refusal = Some((failed_rate, reason, retry));
            }
        }
    }
}

pub(super) fn take_refusal(
    published: &Published,
    auditions: &AuditionGuard,
    rate: Option<u32>,
    compiling: bool,
) -> Option<(u64, String, bool)> {
    if compiling {
        return None;
    }
    let mut current = lock(published);
    let mut pending = lock(auditions);
    let audition = pending.as_mut().filter(|x| x.matches(&current))?;
    let (failed_rate, ..) = audition.refusal.as_ref()?;
    if failed_rate.zip(rate).is_some_and(|(a, b)| a != b) {
        return None;
    }
    let (_, reason, retry) = audition.refusal.take()?;
    let token = audition.token;
    *current = Arc::clone(&audition.committed);
    *pending = None;
    Some((token, reason, retry))
}

/// Builds a live plan whose audible problems are reported when the session installs it.
pub fn live_compile(published: Published, reported: Reported, media_root: PathBuf) -> CompileFn {
    live_compile_with_insert_layout(
        published,
        reported,
        media_root,
        Arc::default(),
        Arc::default(),
    )
}

pub(super) fn live_compile_with_insert_layout(
    published: Published,
    reported: Reported,
    media_root: PathBuf,
    insert_layout: Arc<Mutex<InsertLayout>>,
    auditions: AuditionGuard,
) -> CompileFn {
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(media_root, DEFAULT_BUDGET_BYTES);
    Box::new(move |rate| {
        let (project, committed) = {
            let current = lock(&published);
            let committed = lock(&auditions)
                .as_ref()
                .filter(|a| a.matches(&current))
                .map(|a| Arc::clone(&a.committed));
            (Arc::clone(&current), committed)
        };
        let layout = lock(&insert_layout).clone();
        let mut compile = |project: &Project| {
            store.forget_failures();
            compile_live_with_insert_layout(
                project,
                &mut store,
                &registry,
                rate,
                &layout.latencies,
                &layout.note_inputs,
            )
            .map_err(|error| error.to_string())
        };
        let is_audition = committed.is_some();
        let preview = compile(&project);
        let preview_problem = committed.as_ref().and_then(|committed| match &preview {
            Ok(built) => preview_error(&project, committed, &built.diagnostics),
            Err(error) => Some(error.clone()),
        });
        if let (Some(committed), Some(problem)) = (committed, preview_problem) {
            drop(preview);
            let fallback = match compile(&committed) {
                Ok(plan) => plan,
                Err(error) => {
                    record_refusal(
                        &published,
                        &auditions,
                        &project,
                        Some(rate),
                        format!("无法切换 take 试听：{problem}；工程合成也无法编译：{error}"),
                        false,
                    );
                    return Err(error);
                }
            };
            let retry = cache_busy(&fallback);
            let reason = if retry {
                format!("无法切换 take 试听：{problem}；缓存释放后将重试工程合成。")
            } else if let Some(error) = preview_error(&committed, &committed, &fallback.diagnostics)
            {
                format!("无法切换 take 试听：{problem}；工程合成也有错误：{error}")
            } else {
                format!("无法切换 take 试听，已恢复工程合成：{problem}")
            };
            let mut built = finish_live(fallback, &committed, &reported, false);
            let sync = model_sync(Arc::clone(&published), committed);
            let published = Arc::clone(&published);
            let auditions = Arc::clone(&auditions);
            built.sync = Some(Box::new(move |plan| {
                record_refusal(&published, &auditions, &project, None, reason, retry);
                sync(plan)
            }));
            return Ok(built);
        }
        let compiled = preview?;
        let retry = !is_audition && cache_busy(&compiled);
        let mut built = finish_live(compiled, &project, &reported, retry);
        if is_audition {
            let sync = model_sync(Arc::clone(&published), Arc::clone(&project));
            let auditions = Arc::clone(&auditions);
            built.sync = Some(Box::new(move |plan| {
                if let Some(attempt) = lock(&auditions).as_mut().filter(|x| x.matches(&project)) {
                    attempt.refusal = None;
                }
                sync(plan)
            }));
        } else {
            built.sync = Some(model_sync(Arc::clone(&published), project));
        }
        Ok(built)
    })
}

fn missing_asset(diagnostic: &Diagnostic) -> Option<AssetId> {
    match (diagnostic.subject, &diagnostic.kind) {
        (Subject::Asset(id), DiagnosticKind::AssetUnavailable(AssetFailure::Missing)) => Some(id),
        _ => None,
    }
}

fn unchanged_native_launcher_assets(preview: &Project, committed: &Project) -> BTreeSet<AssetId> {
    if preview.launcher_slots() != committed.launcher_slots() {
        return BTreeSet::new();
    }
    let mut other_uses: BTreeSet<_> = preview
        .clips()
        .values()
        .chain(committed.clips().values())
        .map(|clip| clip.asset)
        .collect();
    let mut native = BTreeSet::new();
    for slot in preview.launcher_slots().values() {
        let LauncherClip::Audio(clip) = slot else {
            continue;
        };
        if clip.stretch_length.is_some()
            || preview.clip_mix_props(clip.id) != committed.clip_mix_props(clip.id)
            || [preview, committed].into_iter().any(|project| {
                project
                    .clip_warp_spec(clip.id)
                    .is_some_and(|spec| spec.mode != WarpStretchMode::Off)
            })
        {
            other_uses.insert(clip.asset);
        } else if committed
            .assets()
            .get(&clip.asset)
            .is_some_and(|asset| preview.assets().get(&clip.asset) == Some(asset))
        {
            native.insert(clip.asset);
        }
    }
    native.retain(|id| !other_uses.contains(id));
    native
}

/// A missing file used only by an unchanged native launcher slot is reported, but is not a take-preview failure.
fn preview_error(
    preview: &Project,
    committed: &Project,
    diagnostics: &[Diagnostic],
) -> Option<String> {
    let mut errors = live_errors(preview, diagnostics).into_iter();
    let first = errors.next()?;
    if missing_asset(first).is_none() {
        return Some(describe(preview, first));
    }
    let unchanged = unchanged_native_launcher_assets(preview, committed);
    std::iter::once(first)
        .chain(errors)
        .find(|error| missing_asset(error).is_none_or(|id| !unchanged.contains(&id)))
        .map(|error| describe(preview, error))
}

fn cache_busy(compiled: &Compiled) -> bool {
    compiled
        .diagnostics
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::Stretch(StretchFailure::CacheBusy)))
}

fn finish_live(compiled: Compiled, project: &Project, reported: &Reported, retry: bool) -> Built {
    let mut lines: Vec<_> = live_errors(project, &compiled.diagnostics)
        .into_iter()
        .map(|diagnostic| describe(project, diagnostic))
        .collect();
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
    let mut diagnostics = PlanDiagnostics::new(Arc::clone(reported), lines);
    diagnostics.retry_after_retirement = retry;
    built.diagnostics = Some(diagnostics);
    built
}

fn live_errors<'a>(project: &Project, diagnostics: &'a [Diagnostic]) -> Vec<&'a Diagnostic> {
    if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return Vec::new();
    }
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
