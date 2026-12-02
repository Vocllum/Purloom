use purloom_core::{ClipId, RateMap, Tick, MAX_TIME};
use crate::legacy_domain::timeline;

use super::Scene;

const REACH: f64 = (MAX_TIME * 2) as f64;

pub(super) fn whole(value: f64) -> i64 {
    if value.is_nan() {
        0
    } else {
        value.round().clamp(-REACH, REACH) as i64
    }
}

pub(super) fn end_at(native: &RateMap, start: i64, frames: i64) -> Option<i64> {
    if !(0..=MAX_TIME).contains(&start) {
        return None;
    }
    let end = native.ceil_tick_at_wide(native.frame_at_wide(start) + i128::from(frames));
    i64::try_from(end).ok().filter(|end| *end <= MAX_TIME)
}

pub(super) fn step_at(scene: &Scene, tick: i64) -> i64 {
    let Scene { project, ctx, .. } = *scene;
    let meter = project.meter_map().meter_at(Tick(tick.clamp(0, MAX_TIME)));
    ctx.grid
        .effective(meter.beat().0, meter.bar().0, ctx.viewport.scale)
}

pub(super) fn snapped(
    scene: &Scene,
    target: i64,
    invert: bool,
    skip: &dyn Fn(ClipId) -> bool,
) -> i64 {
    let snap = scene.snap;
    let step = step_at(scene, target);
    let edges = if snap.enabled != invert && snap.to_edges {
        nearby_edges(scene, target, skip)
    } else {
        Vec::new()
    };
    timeline::snap(target, step, &edges, snap, invert)
}

fn nearby_edges(scene: &Scene, target: i64, skip: &dyn Fn(ClipId) -> bool) -> Vec<i64> {
    let Scene { project, ctx, .. } = *scene;
    let reach = (ctx.viewport.visible_end(ctx.width_px) - ctx.viewport.px_to_tick(0.0))
        .clamp(0.0, MAX_TIME as f64) as i64;
    let low = target.saturating_sub(reach).max(0);
    let high = target.saturating_add(reach).min(MAX_TIME);
    let mut edges = Vec::new();
    for track in project.tracks() {
        let near = project.visible_clips(track.id, Tick((low - 1).max(0)), Tick(high + 1));
        for clip in near.into_iter().filter(|clip| !skip(clip.id)) {
            edges.push(clip.start.0);
            edges.extend(project.clip_end(clip.id).map(|end| end.0));
        }
    }
    edges.retain(|edge| (low..=high).contains(edge));
    edges
}
