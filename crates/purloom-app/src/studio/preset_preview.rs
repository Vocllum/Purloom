use std::collections::BTreeMap;
use std::sync::Arc;

use purloom_audio_io::{AssetStore, Pcm};
use purloom_core::{
    ClipId, Command, DeviceId, ModuleKind, NewNote, ParamKey, Project, SuiteDef, Tick, PPQ,
    SUITE_KIND,
};
use purloom_engine::{
    compile, factory_def, render_blocks, EngineConfig, RenderError, Severity, MAX_ENGINE_RATE,
    MIN_ENGINE_RATE,
};

use super::catalog::{factory_preset_params, registry};

const KIND: &str = "purloom.basic-synth";
const BLOCK: usize = 512;

pub(super) fn frame_count(rate: u32) -> Result<u64, String> {
    if !(MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&rate) {
        return Err("输出采样率不支持预设试听。".into());
    }
    Ok(2 * u64::from(rate))
}

fn phrase(def: SuiteDef, params: BTreeMap<String, f32>) -> purloom_core::Result<Project> {
    let mut project = Project::new();
    let track = project.add_track("Basic Synth")?;
    let device = DeviceId(project.next_id());
    project.apply(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND)?,
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    })?;
    for (name, value) in params {
        project.apply(Command::SetDeviceParam {
            id: device,
            key: ParamKey::new(name)?,
            value: f64::from(value),
        })?;
    }
    let clip = ClipId(project.next_id());
    project.apply(Command::AddNoteClip {
        track,
        start: Tick(0),
        length: Tick(4 * PPQ),
    })?;
    let note = |start, length, key, velocity| NewNote {
        start: Tick(start),
        length: Tick(length),
        key,
        velocity,
    };
    project.apply(Command::AddNotes {
        clip,
        notes: vec![
            note(0, PPQ / 2, 48, 96),
            note(3 * PPQ / 4, PPQ / 2, 55, 82),
            note(3 * PPQ / 2, 5 * PPQ / 4, 63, 91),
        ],
    })?;
    Ok(project)
}

pub(super) fn render(
    preset_name: &str,
    rate: u32,
    budget_bytes: u64,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Arc<Pcm>>, String> {
    if cancelled() {
        return Ok(None);
    }
    let frames = frame_count(rate)?;
    if frames * 8 > budget_bytes {
        return Err("预设试听超过预览内存上限。".into());
    }
    let params =
        factory_preset_params(KIND, preset_name).ok_or("未找到所选的 Basic Synth 工厂预设。")?;
    let def = factory_def(KIND, 1)
        .ok_or("未找到内置 Basic Synth。")?
        .map_err(|e| e.to_string())?;
    let project = phrase(def, params).map_err(|e| e.to_string())?;
    if cancelled() {
        return Ok(None);
    }
    let store = AssetStore::new(Default::default(), 0);
    let compiled = compile(&project, &store, registry(), rate).map_err(|e| e.to_string())?;
    if compiled
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        return Err("无法生成所选预设的试听音色。".into());
    }
    if cancelled() {
        return Ok(None);
    }
    let mut samples = Vec::with_capacity(frames as usize * 2);
    let mut peak = 0.0_f32;
    let rendered = render_blocks(
        EngineConfig::new(rate),
        compiled.plan,
        0,
        frames,
        BLOCK,
        |block| {
            if cancelled() {
                return Err(None);
            }
            for &value in block {
                if !value.is_finite() {
                    return Err(Some("预设试听产生了无效音频。"));
                }
                peak = peak.max(value.abs());
            }
            samples.extend_from_slice(block);
            Ok(())
        },
    );
    match rendered {
        Err(RenderError::Engine(error)) => return Err(error.to_string()),
        Err(RenderError::Sink(Some(message))) => return Err(message.into()),
        Err(RenderError::Sink(None)) => return Ok(None),
        Ok(_) => {}
    }
    if peak < 1e-7 {
        return Err("所选预设没有产生声音。".into());
    }
    let gain = 0.5 / peak.max(1.0);
    for block in samples.chunks_mut(BLOCK * 2) {
        if cancelled() {
            return Ok(None);
        }
        for sample in block {
            *sample *= gain;
        }
    }
    let fade = rate as usize / 50;
    for (index, pair) in samples.rchunks_exact_mut(2).take(fade).enumerate() {
        let scale = index as f32 / fade as f32;
        pair[0] *= scale;
        pair[1] *= scale;
    }
    if cancelled() {
        return Ok(None);
    }
    let pcm = Pcm::new(2, samples.into_boxed_slice()).ok_or("预设试听数据不完整。")?;
    Ok(Some(Arc::new(pcm)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn audition(name: &str, rate: u32) -> Arc<Pcm> {
        let frames = 2 * u64::from(rate);
        let result = render(name, rate, frames * 8, || false).unwrap().unwrap();
        assert_eq!((result.frames, result.channels), (frames, 2));
        assert_eq!(result.samples.len(), frames as usize * 2);
        assert!(result
            .samples
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 0.501));
        assert!(
            result.samples[..rate as usize / 2]
                .iter()
                .any(|v| v.abs() > 0.0001),
            "{name}: silent first note"
        );
        assert!(
            result.samples[rate as usize * 2..]
                .iter()
                .any(|v| v.abs() > 0.0001),
            "{name}: missing last note"
        );
        assert_eq!(&result.samples[result.samples.len() - 2..], &[0.0, 0.0]);
        result
    }

    fn rms(pcm: &Pcm, rate: u32, from_ms: usize, to_ms: usize) -> f64 {
        let at = |ms: usize| ms * rate as usize / 1000 * 2;
        let span = &pcm.samples[at(from_ms)..at(to_ms)];
        (span.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / span.len() as f64).sqrt()
    }

    #[test]
    fn basic_synth_presets_have_distinct_attacks_gaps_and_tails_at_both_output_rates() {
        for rate in [44_100, 48_000] {
            let pad = audition("Warm Pad", rate);
            let pluck = audition("Pluck Lead", rate);
            let bass = audition("Sub Bass", rate);
            assert!(rms(&pad, rate, 0, 35) < rms(&pad, rate, 160, 230));
            assert!(rms(&pluck, rate, 290, 350) < rms(&pluck, rate, 40, 140) * 0.1);
            assert!(rms(&pad, rate, 1450, 1575) > rms(&pluck, rate, 1450, 1575) + 1e-5);
            for (a, b) in [(&pad, &pluck), (&pluck, &bass), (&pad, &bass)] {
                let delta = a
                    .samples
                    .iter()
                    .zip(b.samples.iter())
                    .map(|(x, y)| f64::from(x - y).powi(2))
                    .sum::<f64>();
                assert!(
                    delta / a.samples.len() as f64 > 1e-8,
                    "presets collapsed to one sound"
                );
            }
            let replay = audition("Warm Pad", rate);
            assert_eq!(*pad, *replay);
        }
    }

    #[test]
    fn basic_synth_preview_honours_byte_limit_and_cancels_inside_the_render() {
        assert!(frame_count(0).is_err());
        assert!(frame_count(u32::MAX).is_err());
        assert!(frame_count(MAX_ENGINE_RATE).unwrap() * 8 <= 6_144_000);
        let rate = 48_000;
        let budget = frame_count(rate).unwrap() * 8;
        assert!(render("Init", rate, budget - 1, || false).is_err());
        assert!(render("not a preset", rate, budget, || false).is_err());
        assert!(render("Init", rate, budget, || true).unwrap().is_none());
        let polls = Cell::new(0_usize);
        let stop_after = rate as usize / BLOCK;
        let result = render("Init", rate, budget, || {
            polls.set(polls.get() + 1);
            polls.get() >= stop_after
        })
        .unwrap();
        assert!(result.is_none());
        assert_eq!(polls.get(), stop_after);
        audition("Init", rate);
    }
}
