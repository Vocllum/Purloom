//! Phase 2 End-to-End Closed-Loop Verification Tests (`phase2_loops`).
//!
//! Verifies 5 full production closed loops across `V2Controller`, `Studio`,
//! `purloom_engine` offline/processor rendering, DSP telemetry, and `V2Workbench` UI:
//! 1. Live automation recording (`Touch` / `Latch` / `Write`), 1-step Undo, and offline WAV RMS proof.
//! 2. Sidechain ducking WAV RMS proof (> 6 dB drop) and live `CompressorGrSample` telemetry (> 1 dB).
//! 3. Audio warp 2x ratio WAV span doubling and 1-step Undo restoration.
//! 4. Modular graph view open, add/move/connect/disconnect nodes & wires, and 1-step Undo stack.
//! 5. Wired Launcher actions, Preferences/Settings Theme tab + custom theme import, docked PianoRoll,
//!    `Shift+Enter` view toggle, and `ID_CLIP_DOCK_PREVIEW_STRIP` playhead scrub.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::studio::{AutoWriteMode, Studio};
use purloom_app::{QueuedV2Dialogs, V2Controller};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    ClipId, Command as CoreCommand, DeviceId, ModuleKind, ParamKey, Target, Tick, TrackId,
    TrackKind, TrackMix, WarpStretchMode, PPQ,
};
use purloom_engine::{
    compile_with_project_fades, prepare_assets, render_blocks, DspProbePacket, Engine,
    EngineConfig, ModuleRegistry,
};
use purloom_features::device_dock::ID_CLIP_DOCK_PREVIEW_STRIP;
use purloom_features::shell::ShellDialogSlot;
use purloom_features::{
    piano_roll, ClipKindVm, ControlPhase, SettingsTab, TrackKindVm, V2Action, ViewMode,
};
use purloom_gfx::{Color, Point};
use purloom_ui_core::{BottomTab, InputEvent, Key, Modifiers, PointerButton};

use crate::harness::{
    aluminum_theme_fixture_path, ensure_silent_audio_env, load_aluminum_palette, null_services,
    write_test_wav, TempDir, DEFAULT_DT, DEFAULT_H, DEFAULT_SCALE, DEFAULT_W,
};

const SAMPLE_RATE: u32 = 48_000;
const BLOCK_FRAMES: usize = 512;

fn make_empty_controller(dir: &TempDir, name: &str) -> V2Controller {
    ensure_silent_audio_env();
    let proj_dir = dir.child(name);
    let _ = purloom_app::lifecycle::create_project(&proj_dir).expect("create empty project");
    let studio = Studio::open_folder(&proj_dir, null_services()).expect("open empty project");
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);
    ctrl
}

fn make_reference_controller(dir: &TempDir, name: &str) -> V2Controller {
    ensure_silent_audio_env();
    let proj_dir = dir.child(name);
    let studio = Studio::create_reference(proj_dir, null_services()).expect("create reference");
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.studio_mut().wait_waveforms();
    let _ = ctrl.poll_and_sync(0.0);
    ctrl
}

fn dispatch_and_sync(ctrl: &mut V2Controller, actions: &[V2Action]) {
    ctrl.dispatch_actions(actions);
    let _ = ctrl.poll_and_sync(0.0);
}

fn pump_ctrl_until(
    ctrl: &mut V2Controller,
    timeout: Duration,
    mut pred: impl FnMut(&V2Controller) -> bool,
) -> bool {
    let start = Instant::now();
    let deadline = start + timeout;
    while Instant::now() < deadline {
        let _ = ctrl.poll_and_sync(start.elapsed().as_secs_f64());
        if pred(ctrl) {
            return true;
        }
        thread::sleep(Duration::from_millis(8));
    }
    false
}

pub(super) fn render_project_offline(ctrl: &V2Controller, frames: u64) -> Vec<f32> {
    render_project_at_rate(ctrl, frames, SAMPLE_RATE)
}

pub(super) fn render_project_at_rate(ctrl: &V2Controller, frames: u64, rate: u32) -> Vec<f32> {
    let project = ctrl.studio().project();
    let folder = ctrl
        .studio()
        .folder()
        .expect("project folder must exist for offline render");
    let mut store = AssetStore::new(folder.to_path_buf(), DEFAULT_BUDGET_BYTES);
    prepare_assets(project, &mut store, rate).expect("prepare_assets");
    let registry = ModuleRegistry::builtin();
    let compiled = compile_with_project_fades(project, &store, &registry, rate)
        .expect("compile_with_project_fades");
    let mut out = Vec::with_capacity((frames as usize) * 2);
    render_blocks(
        EngineConfig::new(rate),
        compiled.plan,
        0,
        frames,
        BLOCK_FRAMES,
        |chunk| -> Result<(), Infallible> {
            out.extend_from_slice(chunk);
            Ok(())
        },
    )
    .expect("render_blocks");
    out
}

fn render_project_with_probe(
    ctrl: &V2Controller,
    frames: usize,
) -> (Vec<f32>, Vec<DspProbePacket>) {
    let project = ctrl.studio().project();
    let folder = ctrl
        .studio()
        .folder()
        .expect("project folder must exist for processor render");
    let mut store = AssetStore::new(folder.to_path_buf(), DEFAULT_BUDGET_BYTES);
    prepare_assets(project, &mut store, SAMPLE_RATE).expect("prepare_assets");
    let registry = ModuleRegistry::builtin();
    let compiled = compile_with_project_fades(project, &store, &registry, SAMPLE_RATE)
        .expect("compile_with_project_fades");

    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(SAMPLE_RATE), compiled.plan).expect("Engine::new");
    let mut probe_rx = processor.attach_dsp_probe_ring(4096);
    engine.seek(0).expect("seek(0)");
    processor.process(&mut []);
    engine.play().expect("play()");

    let mut out = Vec::with_capacity(frames * 2);
    let mut packets = Vec::new();
    let mut block = vec![0.0_f32; BLOCK_FRAMES * 2];
    let mut rendered = 0usize;
    while rendered < frames {
        let span = (frames - rendered).min(BLOCK_FRAMES);
        let slice = &mut block[..span * 2];
        processor.process(slice);
        out.extend_from_slice(slice);
        probe_rx.drain_all(|pkt| packets.push(pkt));
        rendered += span;
    }
    (out, packets)
}

fn rms_interleaved(samples: &[f32], start_frame: usize, end_frame: usize) -> f64 {
    let s = (start_frame * 2).min(samples.len());
    let e = (end_frame * 2).min(samples.len());
    if e <= s {
        return 0.0;
    }
    let slice = &samples[s..e];
    let sum_sq: f64 = slice.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    (sum_sq / slice.len() as f64).sqrt()
}

fn rms_db(rms: f64) -> f64 {
    if rms <= 1e-12 {
        -120.0
    } else {
        20.0 * rms.log10()
    }
}

fn last_active_frame(samples: &[f32], threshold: f32) -> Option<usize> {
    let total_frames = samples.len() / 2;
    for f in (0..total_frames).rev() {
        let l = samples[f * 2].abs();
        let r = samples[f * 2 + 1].abs();
        if l > threshold || r > threshold {
            return Some(f);
        }
    }
    None
}

fn import_wav_at(
    ctrl: &mut V2Controller,
    track_id: TrackId,
    wav_path: &Path,
    start_tick: Tick,
) -> ClipId {
    let before: Vec<ClipId> = ctrl.studio().project().clips().keys().copied().collect();
    dispatch_and_sync(
        ctrl,
        &[
            V2Action::SelectTrack(track_id.0),
            V2Action::SetPlayheadTick(start_tick.0 as f64),
            V2Action::ImportAudio {
                files: vec![wav_path.to_path_buf()],
            },
        ],
    );
    let imported = pump_ctrl_until(ctrl, Duration::from_secs(5), |c| {
        c.studio()
            .project()
            .clips()
            .keys()
            .any(|id| !before.contains(id))
    });
    assert!(
        imported,
        "timed out waiting for ImportAudio ({}) to create clip; last_error={:?}",
        wav_path.display(),
        ctrl.last_error()
    );
    let cid = ctrl
        .studio()
        .project()
        .clips()
        .keys()
        .copied()
        .find(|id| !before.contains(id))
        .expect("imported clip should be present in project");
    // Ensure clip sits on the target track at the exact requested start_tick.
    let clip = ctrl.studio().project().clips()[&cid];
    if clip.track != track_id || clip.start != start_tick {
        let applied = ctrl.studio_mut().commit(CoreCommand::MoveClip {
            id: cid,
            track: track_id,
            start: start_tick,
        });
        assert!(
            applied.message.is_none(),
            "MoveClip failed: {:?}",
            applied.message
        );
        let _ = ctrl.poll_and_sync(0.0);
    }
    cid
}

fn seek_playing_to(ctrl: &mut V2Controller, tick: i64) {
    dispatch_and_sync(ctrl, &[V2Action::SetPlayheadTick(tick as f64)]);
    let reached = pump_ctrl_until(ctrl, Duration::from_millis(600), |c| {
        let pos = c.studio().playhead_tick().0;
        pos >= tick.saturating_sub(120) && pos <= tick.saturating_add(960)
    });
    assert!(
        reached,
        "playhead did not seek near tick {tick} (got {})",
        ctrl.studio().playhead_tick().0
    );
}

#[test]
fn p2_live_automation_recording_touch_latch_write_and_wav_proof() {
    let dir = TempDir::new("p2-live-auto");
    let mut ctrl = make_empty_controller(&dir, "proj");

    // Add a track with a continuous 2.5 s 440 Hz sine clip (beats 0..5 at 120 BPM).
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::AddTrack {
            kind: TrackKindVm::Audio,
            name: Some("Auto Tone".to_owned()),
        }],
    );
    let tid = ctrl
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Auto Tone")
        .expect("Auto Tone track")
        .id;

    let wav_path = dir.child("tone_440.wav");
    write_test_wav(&wav_path, 440.0, 0.5, 2.5);
    let _cid = import_wav_at(&mut ctrl, tid, &wav_path, Tick(0));
    dispatch_and_sync(
        &mut ctrl,
        &[
            V2Action::SelectTrack(tid.0),
            V2Action::SetTrackGainDb {
                track_id: tid.0,
                db: 0.0,
                phase: ControlPhase::End,
            },
        ],
    );

    // Wait for audio backend to initialize cleanly.
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some()
        }),
        "null audio backend did not attach"
    );

    // Render unattenuated baseline over beats 0..4 (2.0 s = 96,000 frames at 120 BPM).
    let total_frames = (SAMPLE_RATE * 2) as u64;
    let baseline_pcm = render_project_offline(&ctrl, total_frames);
    // Region inside beats 2.5..3.5 (1.25 s .. 1.75 s = frames 60,000..84,000).
    let region_start = (SAMPLE_RATE as usize * 5) / 4;
    let region_end = (SAMPLE_RATE as usize * 7) / 4;
    let baseline_rms = rms_interleaved(&baseline_pcm, region_start, region_end);
    let baseline_db = rms_db(baseline_rms);
    assert!(
        baseline_rms > 0.2,
        "baseline sine should be audible (rms={baseline_rms:.4})"
    );

    let gain_target = Target::Gain(tid);
    let gain_lane_point_count = |c: &V2Controller| -> usize {
        c.studio()
            .project()
            .lanes()
            .values()
            .filter(|l| l.target == gain_target)
            .map(|l| l.points().len())
            .sum()
    };

    // -------------------------------------------------------------------------
    // 1. Touch mode: Begin -> Update -> End while playing, verify lane + 1-step Undo
    // -------------------------------------------------------------------------
    dispatch_and_sync(&mut ctrl, &[V2Action::CycleAutoWriteMode]);
    assert_eq!(ctrl.auto_write_mode(), AutoWriteMode::Touch);

    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetPlayheadTick(0.0), V2Action::TogglePlay],
    );
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| s.playing)
        }),
        "playback did not start in Touch mode"
    );

    seek_playing_to(&mut ctrl, PPQ / 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -6.0,
            phase: ControlPhase::Begin,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ + PPQ / 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -18.0,
            phase: ControlPhase::Update,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ * 2 + PPQ / 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -12.0,
            phase: ControlPhase::End,
        }],
    );
    dispatch_and_sync(&mut ctrl, &[V2Action::TogglePlay]);
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| !s.playing)
        }),
        "playback did not stop after Touch pass"
    );

    let touch_points = gain_lane_point_count(&ctrl);
    assert!(
        touch_points >= 2,
        "Touch mode must record Target::Gain points (got {touch_points})"
    );
    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        gain_lane_point_count(&ctrl),
        0,
        "1-step Undo must cleanly remove Touch automation batch"
    );

    // Reset static track gain back to 0 dB while stopped.
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: 0.0,
            phase: ControlPhase::End,
        }],
    );

    // -------------------------------------------------------------------------
    // 2. Latch mode: Begin -> Update -> End, advance playhead while latched, Stop -> flush + 1-step Undo
    // -------------------------------------------------------------------------
    dispatch_and_sync(&mut ctrl, &[V2Action::CycleAutoWriteMode]);
    assert_eq!(ctrl.auto_write_mode(), AutoWriteMode::Latch);

    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetPlayheadTick(0.0), V2Action::TogglePlay],
    );
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| s.playing)
        }),
        "playback did not start in Latch mode"
    );

    seek_playing_to(&mut ctrl, PPQ / 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -10.0,
            phase: ControlPhase::Begin,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -20.0,
            phase: ControlPhase::Update,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ + PPQ / 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -20.0,
            phase: ControlPhase::End,
        }],
    );
    // Advance playhead while Latch holds the last written value, then Stop to flush.
    seek_playing_to(&mut ctrl, PPQ * 3);
    dispatch_and_sync(&mut ctrl, &[V2Action::Stop]);
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| !s.playing)
        }),
        "playback did not stop after Latch pass"
    );

    let latch_points = gain_lane_point_count(&ctrl);
    assert!(
        latch_points >= 2,
        "Latch mode must record Target::Gain points on stop/flush (got {latch_points})"
    );
    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        gain_lane_point_count(&ctrl),
        0,
        "1-step Undo must cleanly remove Latch automation batch"
    );

    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: 0.0,
            phase: ControlPhase::End,
        }],
    );

    // -------------------------------------------------------------------------
    // 3. Re-record a -24.0 dB gain pull-down over beats 2..4 (Latch mode) + offline WAV RMS proof
    // -------------------------------------------------------------------------
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetPlayheadTick(0.0), V2Action::TogglePlay],
    );
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| s.playing)
        }),
        "playback did not start for -24 dB WAV proof pass"
    );

    // Hold 0.0 dB from beat 0..2, then pull down to -24.0 dB across beats 2..4.
    seek_playing_to(&mut ctrl, PPQ / 4);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: 0.0,
            phase: ControlPhase::Begin,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ * 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -24.0,
            phase: ControlPhase::Update,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ * 3);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -24.0,
            phase: ControlPhase::Update,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ * 4);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -24.0,
            phase: ControlPhase::End,
        }],
    );
    dispatch_and_sync(&mut ctrl, &[V2Action::Stop]);
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| !s.playing)
        }),
        "playback did not stop after -24 dB pass"
    );

    let final_points = gain_lane_point_count(&ctrl);
    assert!(
        final_points >= 2,
        "final -24 dB automation lane must exist (got {final_points} points)"
    );

    let automated_pcm = render_project_offline(&ctrl, total_frames);
    let automated_rms = rms_interleaved(&automated_pcm, region_start, region_end);
    let automated_db = rms_db(automated_rms);
    let drop_db = baseline_db - automated_db;

    eprintln!(
        "[p2_live_auto] baseline={baseline_db:.2} dBFS, automated={automated_db:.2} dBFS, drop={drop_db:.2} dB (points={final_points})"
    );
    assert!(
        drop_db > 6.0,
        "automated region (beats 2.5..3.5) should be > 6.0 dB quieter than baseline; got baseline={baseline_db:.2} dBFS, automated={automated_db:.2} dBFS, drop={drop_db:.2} dB"
    );

    // Undo the -24 dB pass and reset static track gain before verifying Write mode.
    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        gain_lane_point_count(&ctrl),
        0,
        "1-step Undo must cleanly remove -24 dB Latch automation batch"
    );
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: 0.0,
            phase: ControlPhase::End,
        }],
    );

    // -------------------------------------------------------------------------
    // 4. Write mode: cycle Latch -> Write, record gain pass, verify points + 1-step Undo
    // -------------------------------------------------------------------------
    dispatch_and_sync(&mut ctrl, &[V2Action::CycleAutoWriteMode]);
    assert_eq!(ctrl.auto_write_mode(), AutoWriteMode::Write);

    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetPlayheadTick(0.0), V2Action::TogglePlay],
    );
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| s.playing)
        }),
        "playback did not start in Write mode"
    );
    seek_playing_to(&mut ctrl, PPQ * 2);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -18.0,
            phase: ControlPhase::Begin,
        }],
    );
    seek_playing_to(&mut ctrl, PPQ * 3);
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetTrackGainDb {
            track_id: tid.0,
            db: -18.0,
            phase: ControlPhase::End,
        }],
    );
    dispatch_and_sync(&mut ctrl, &[V2Action::Stop]);
    assert!(
        pump_ctrl_until(&mut ctrl, Duration::from_secs(2), |c| {
            c.studio().audio().is_some_and(|s| !s.playing)
        }),
        "playback did not stop after Write pass"
    );
    let write_points = gain_lane_point_count(&ctrl);
    assert!(
        write_points >= 2,
        "Write mode must record Target::Gain points (got {write_points})"
    );
    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        gain_lane_point_count(&ctrl),
        0,
        "1-step Undo must cleanly remove Write automation batch"
    );
}

#[test]
fn p2_sidechain_ducking_wav_rms_and_gr_telemetry() {
    let dir = TempDir::new("p2-sidechain");
    let mut ctrl = make_empty_controller(&dir, "proj");

    // Create a muted parent Group for Kick so Kick feeds post-fader sidechain at full level
    // while contributing 0.0 to the master mix output (isolating pure Bass RMS).
    let sc_group = TrackId(ctrl.studio().project().next_id());
    let applied = ctrl.studio_mut().commit(CoreCommand::AddTrackWithKind {
        name: "SC Mute Bus".to_owned(),
        kind: TrackKind::Group,
        parent_group: None,
    });
    assert!(applied.message.is_none(), "{:?}", applied.message);
    let applied = ctrl.studio_mut().commit(CoreCommand::SetTrackMix {
        id: sc_group,
        mix: TrackMix {
            gain: 1.0,
            pan: 0.0,
            mute: true,
            solo: false,
        },
    });
    assert!(applied.message.is_none(), "{:?}", applied.message);

    // Kick track under muted SC Group: unmuted post-fader signal at full 0 dBFS for sidechain tap.
    let kick_id = TrackId(ctrl.studio().project().next_id());
    let applied = ctrl.studio_mut().commit(CoreCommand::AddTrackWithKind {
        name: "Kick".to_owned(),
        kind: TrackKind::AudioOrInstrument,
        parent_group: Some(sc_group),
    });
    assert!(applied.message.is_none(), "{:?}", applied.message);

    // Bass track directly to output: continuous steady sine below threshold so self-compression = 0 dB.
    let bass_id = TrackId(ctrl.studio().project().next_id());
    let applied = ctrl.studio_mut().commit(CoreCommand::AddTrackWithKind {
        name: "Bass".to_owned(),
        kind: TrackKind::AudioOrInstrument,
        parent_group: None,
    });
    assert!(applied.message.is_none(), "{:?}", applied.message);
    let _ = ctrl.poll_and_sync(0.0);

    // Kick bursts: 0.45 s of loud 220 Hz sine (-0.45 dBFS) on beats 1 (tick 0) & 3 (tick 2*PPQ).
    let kick_wav = dir.child("kick_hit.wav");
    write_test_wav(&kick_wav, 220.0, 0.95, 0.45);
    let _k1 = import_wav_at(&mut ctrl, kick_id, &kick_wav, Tick(0));
    let _k2 = import_wav_at(&mut ctrl, kick_id, &kick_wav, Tick(2 * PPQ));

    // Bass tone: continuous 2.0 s 110 Hz sine at amp=0.20 (-13.98 dBFS peak).
    let bass_wav = dir.child("bass_steady.wav");
    write_test_wav(&bass_wav, 110.0, 0.20, 2.0);
    let _b1 = import_wav_at(&mut ctrl, bass_id, &bass_wav, Tick(0));

    // Add `purloom.compressor` to Bass:
    // threshold_db = -12.0 dB (norm 0.80 in [-60..0]), ratio = 20:1 (norm 1.0),
    // knee_db = 0.0 dB (norm 0.0), attack_ms = ~0.3 ms (norm 0.15),
    // release_ms = ~40 ms (norm 0.35), makeup_db = 0.0 dB (norm 1/3), mix = 1.0.
    // Without sidechain: Bass peak (-13.98 dBFS) < -12.0 dB -> 0 dB GR.
    // With Kick sidechain (-0.45 dBFS): +11.55 dB over threshold -> ~11 dB GR!
    let mut comp_params = BTreeMap::new();
    comp_params.insert(ParamKey::new("threshold_db").unwrap(), 0.80_f64);
    comp_params.insert(ParamKey::new("ratio").unwrap(), 1.0_f64);
    comp_params.insert(ParamKey::new("knee_db").unwrap(), 0.0_f64);
    comp_params.insert(ParamKey::new("attack_ms").unwrap(), 0.15_f64);
    comp_params.insert(ParamKey::new("release_ms").unwrap(), 0.35_f64);
    comp_params.insert(ParamKey::new("makeup_db").unwrap(), 1.0_f64 / 3.0_f64);
    comp_params.insert(ParamKey::new("mix").unwrap(), 1.0_f64);

    let applied = ctrl.studio_mut().commit(CoreCommand::AddDevice {
        track: bass_id,
        position: 0,
        kind: ModuleKind::new("purloom.compressor").unwrap(),
        module_version: 1,
        enabled: true,
        params: comp_params,
    });
    assert!(applied.message.is_none(), "{:?}", applied.message);
    let _ = ctrl.poll_and_sync(0.0);

    let total_frames = (SAMPLE_RATE * 2) as usize; // 2.0 s = 4 beats at 120 BPM
                                                   // Measure RMS squarely inside Kick hits (beat 1: 0.05..0.40s, beat 3: 1.05..1.40s).
    let hit1_s = SAMPLE_RATE as usize / 20;
    let hit1_e = (SAMPLE_RATE as usize * 2) / 5;
    let hit3_s = SAMPLE_RATE as usize + hit1_s;
    let hit3_e = SAMPLE_RATE as usize + hit1_e;

    // 1. Baseline render WITHOUT sidechain_source.
    let (dry_pcm, dry_packets) = render_project_with_probe(&ctrl, total_frames);
    let dry_hit1_db = rms_db(rms_interleaved(&dry_pcm, hit1_s, hit1_e));
    let dry_hit3_db = rms_db(rms_interleaved(&dry_pcm, hit3_s, hit3_e));
    let dry_max_gr = dry_packets
        .iter()
        .filter_map(|p| match *p {
            DspProbePacket::CompressorGrSample {
                track_id, gr_db, ..
            } if track_id == bass_id.0 => Some(gr_db),
            _ => None,
        })
        .fold(0.0_f32, f32::max);

    // 2. Wire sidechain_source = Some(kick_id) via V2Action::SetSidechainSource.
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetSidechainSource {
            track_id: bass_id.0,
            source_label: "Kick".to_owned(),
        }],
    );
    assert_eq!(
        ctrl.studio()
            .project()
            .track_io_route(bass_id)
            .and_then(|io| io.sidechain_source),
        Some(kick_id),
        "V2Action::SetSidechainSource must route Kick -> Bass sidechain_source"
    );

    let (ducked_pcm, sc_packets) = render_project_with_probe(&ctrl, total_frames);
    let ducked_hit1_db = rms_db(rms_interleaved(&ducked_pcm, hit1_s, hit1_e));
    let ducked_hit3_db = rms_db(rms_interleaved(&ducked_pcm, hit3_s, hit3_e));

    // Also check beat 2 (Kick silent: 0.65..0.95s) recovers cleanly.
    let quiet2_s = (SAMPLE_RATE as usize * 65) / 100;
    let quiet2_e = (SAMPLE_RATE as usize * 95) / 100;
    let ducked_quiet2_db = rms_db(rms_interleaved(&ducked_pcm, quiet2_s, quiet2_e));

    let duck_drop_hit1_db = dry_hit1_db - ducked_hit1_db;
    let duck_drop_hit3_db = dry_hit3_db - ducked_hit3_db;

    let mut gr_samples = 0usize;
    let mut max_gr_db = 0.0_f32;
    for pkt in &sc_packets {
        if let DspProbePacket::CompressorGrSample {
            track_id,
            device_idx,
            gr_db,
            ..
        } = *pkt
        {
            if track_id == bass_id.0 && device_idx == 0 {
                gr_samples += 1;
                max_gr_db = max_gr_db.max(gr_db);
            }
        }
    }

    eprintln!(
        "[p2_sidechain] dry_hit1={dry_hit1_db:.2} dBFS, ducked_hit1={ducked_hit1_db:.2} dBFS (drop={duck_drop_hit1_db:.2} dB); dry_hit3={dry_hit3_db:.2} dBFS, ducked_hit3={ducked_hit3_db:.2} dBFS (drop={duck_drop_hit3_db:.2} dB); beat2_recover={ducked_quiet2_db:.2} dBFS; dry_max_gr={dry_max_gr:.2} dB, sc_max_gr={max_gr_db:.2} dB ({gr_samples} pkts)"
    );

    assert!(
        duck_drop_hit1_db > 6.0,
        "Bass RMS during beat 1 Kick hit must drop > 6.0 dB vs no-sidechain baseline (got {duck_drop_hit1_db:.2} dB)"
    );
    assert!(
        duck_drop_hit3_db > 6.0,
        "Bass RMS during beat 3 Kick hit must drop > 6.0 dB vs no-sidechain baseline (got {duck_drop_hit3_db:.2} dB)"
    );
    assert!(
        ducked_quiet2_db - ducked_hit1_db > 6.0,
        "Bass should recover during Kick silence on beat 2 (beat2={ducked_quiet2_db:.2} dBFS vs hit1={ducked_hit1_db:.2} dBFS)"
    );
    assert!(
        gr_samples > 0 && max_gr_db > 1.0,
        "DspProbeConsumer must receive CompressorGrSample for Bass with gr_db > 1.0 (samples={gr_samples}, max_gr_db={max_gr_db:.2})"
    );
}

#[test]
fn p2_audio_warp_ratio_2x_wav_span_and_undo() {
    let dir = TempDir::new("p2-audio-warp");
    let mut ctrl = make_empty_controller(&dir, "proj");

    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::AddTrack {
            kind: TrackKindVm::Audio,
            name: Some("Warp Track".to_owned()),
        }],
    );
    let tid = ctrl
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Warp Track")
        .expect("Warp Track")
        .id;

    // 0.5 s steady 440 Hz sine at 48 kHz = 24,000 frames placed at tick 0.
    let wav_path = dir.child("sine_half_sec.wav");
    write_test_wav(&wav_path, 440.0, 0.5, 0.5);
    let cid = import_wav_at(&mut ctrl, tid, &wav_path, Tick(0));

    let window_frames = (SAMPLE_RATE * 3 / 2) as u64; // 1.5 s = 72,000 frames
    let baseline_pcm = render_project_offline(&ctrl, window_frames);
    let baseline_last = last_active_frame(&baseline_pcm, 0.01)
        .expect("baseline audio clip must produce non-zero audio");
    assert!(
        (22_000..=25_000).contains(&baseline_last),
        "baseline 0.5 s clip should end near 24,000 frames (got {baseline_last})"
    );

    // Check 0.75 s region (frames 33,600..38,400) is silent in baseline.
    let probe_start = 33_600_usize;
    let probe_end = 38_400_usize;
    let baseline_750ms_rms = rms_interleaved(&baseline_pcm, probe_start, probe_end);
    assert!(
        baseline_750ms_rms < 1e-4,
        "baseline must be silent at 0.75 s (rms={baseline_750ms_rms:.6})"
    );

    // Set Polyphonic warp mode for continuous time-stretching of a sustained sine wave,
    // then dispatch SetClipWarpRatio 2.0 via V2Controller.
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetClipWarpMode {
            clip_id: cid.0,
            mode: "Polyphonic".to_owned(),
        }],
    );
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::SetClipWarpRatio {
            clip_id: cid.0,
            ratio: 2.0,
            phase: ControlPhase::End,
        }],
    );

    assert!(
        ctrl.studio().project().clips()[&cid]
            .stretch_length
            .is_some(),
        "stretch_length must be Some after 2.0x SetClipWarpRatio"
    );
    let warp_spec = ctrl
        .studio()
        .project()
        .clip_warp_spec(cid)
        .expect("clip_warp_spec must be present after 2.0x SetClipWarpRatio");
    assert_ne!(
        warp_spec.mode,
        WarpStretchMode::Off,
        "warp mode must be non-Off after 2.0x SetClipWarpRatio"
    );

    // Render 1.5 s warped WAV and verify span ~2x baseline (~48,000 frames).
    let warped_pcm = render_project_offline(&ctrl, window_frames);
    let warped_last = last_active_frame(&warped_pcm, 0.01)
        .expect("warped audio clip must produce non-zero audio");
    let warped_750ms_rms = rms_interleaved(&warped_pcm, probe_start, probe_end);
    let min_expected = (baseline_last as f64 * 1.8).round() as usize;
    let max_expected = (baseline_last as f64 * 2.2).round() as usize;

    eprintln!(
        "[p2_audio_warp] baseline_last={baseline_last} frames, warped_last={warped_last} frames (ratio={:.2}x), 750ms_rms baseline={baseline_750ms_rms:.6} -> warped={warped_750ms_rms:.4}",
        warped_last as f64 / baseline_last as f64
    );

    assert!(
        warped_last >= min_expected && warped_last <= max_expected,
        "warped 2x audio span must be within 1.8x..2.2x of baseline ({min_expected}..={max_expected}), got {warped_last}"
    );
    assert!(
        warped_750ms_rms > 0.05,
        "warped clip must have strong audio energy at 0.75 s (got rms={warped_750ms_rms:.4})"
    );

    // 1-step Undo must restore stretch_length back to None (1.0x).
    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        ctrl.studio().project().clips()[&cid].stretch_length,
        None,
        "1-step Undo must restore clip stretch_length back to None"
    );
}

#[test]
fn p2_modular_graph_add_move_connect_disconnect_and_undo() {
    let dir = TempDir::new("p2-mod-graph");
    let mut ctrl = make_reference_controller(&dir, "ref_proj");

    // Select Bass track and find a Suite device (e.g. `purloom.fm-synth` or `purloom.compressor`).
    let bass_track = ctrl
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Bass")
        .expect("Bass track in reference project");
    let bass_id = bass_track.id;
    let suite_dev = bass_track
        .devices
        .iter()
        .find(|d| d.inner.is_some())
        .expect("Bass track must contain a Suite device");
    let suite_id = suite_dev.id.0;

    dispatch_and_sync(
        &mut ctrl,
        &[
            V2Action::SelectTrack(bass_id.0),
            V2Action::ToggleDeviceGraphView(suite_id),
        ],
    );

    assert_eq!(
        ctrl.vm().open_device_graph_id,
        Some(suite_id),
        "ToggleDeviceGraphView must open graph for suite_id={suite_id}"
    );
    assert!(
        ctrl.vm()
            .device_graphs
            .iter()
            .any(|g| g.owner_device_id == suite_id),
        "vm.device_graphs must contain suite_id={suite_id}"
    );

    let suite_snapshot = |c: &V2Controller| {
        c.studio()
            .project()
            .device(DeviceId(suite_id))
            .expect("suite device")
            .inner
            .as_deref()
            .expect("suite inner")
            .clone()
    };

    let init_suite = suite_snapshot(&ctrl);
    let init_node_count = init_suite.nodes.len();
    let init_wire_count = init_suite.wires.len();
    let init_node_ids: Vec<DeviceId> = init_suite.nodes.iter().map(|n| n.id).collect();
    let init_wire_ids: Vec<u64> = init_suite.wires.iter().map(|w| w.id.0).collect();

    // Pick a valid existing audio output source (either an internal node output or suite input).
    let (src_node, src_port) = ctrl
        .vm()
        .device_graphs
        .iter()
        .find(|g| g.owner_device_id == suite_id)
        .and_then(|g| {
            g.nodes.iter().find_map(|n| {
                n.outputs
                    .iter()
                    .find(|p| p.domain == purloom_features::snapshot::GraphPortDomainVm::Audio)
                    .map(|p| (Some(n.id), p.key.clone()))
            })
        })
        .unwrap_or_else(|| (None, "in".to_owned()));

    // 1. AddGraphNode (`purloom.gain` at (240, 120)).
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::AddGraphNode {
            owner_id: suite_id,
            kind: "purloom.gain".to_owned(),
            x: 240.0,
            y: 120.0,
        }],
    );
    assert!(
        ctrl.last_error().is_none(),
        "AddGraphNode errored: {:?}",
        ctrl.last_error()
    );

    let after_add = suite_snapshot(&ctrl);
    assert_eq!(after_add.nodes.len(), init_node_count + 1);
    let new_node_id = after_add
        .nodes
        .iter()
        .find(|n| !init_node_ids.contains(&n.id))
        .expect("newly added purloom.gain node")
        .id;
    let pos_after_add = after_add
        .node_positions
        .get(&new_node_id)
        .expect("position for newly added node");
    assert!(
        (pos_after_add.x() - 240.0).abs() < 0.01 && (pos_after_add.y() - 120.0).abs() < 0.01,
        "expected added node at (240, 120), got ({}, {})",
        pos_after_add.x(),
        pos_after_add.y()
    );

    // 2. MoveGraphNode -> (360, 180).
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::MoveGraphNode {
            owner_id: suite_id,
            node_id: new_node_id.0,
            x: 360.0,
            y: 180.0,
            phase: ControlPhase::End,
        }],
    );
    let after_move = suite_snapshot(&ctrl);
    let pos_after_move = after_move
        .node_positions
        .get(&new_node_id)
        .expect("position after move");
    assert!(
        (pos_after_move.x() - 360.0).abs() < 0.01 && (pos_after_move.y() - 180.0).abs() < 0.01,
        "expected moved node at (360, 180), got ({}, {})",
        pos_after_move.x(),
        pos_after_move.y()
    );

    // 3. ConnectGraphPorts -> connect valid audio output to new gain node's `in` port.
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::ConnectGraphPorts {
            owner_id: suite_id,
            from_node: src_node,
            from_port: src_port.clone(),
            to_node: Some(new_node_id.0),
            to_port: "in".to_owned(),
            amount: 1.0,
        }],
    );
    assert!(
        ctrl.last_error().is_none(),
        "ConnectGraphPorts errored: {:?}",
        ctrl.last_error()
    );
    let after_connect = suite_snapshot(&ctrl);
    assert_eq!(after_connect.wires.len(), init_wire_count + 1);
    let new_wire_id = after_connect
        .wires
        .iter()
        .find(|w| !init_wire_ids.contains(&w.id.0))
        .expect("newly created wire")
        .id
        .0;

    // 4. DisconnectGraphPorts -> wire count returns to init_wire_count.
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::DisconnectGraphPorts {
            owner_id: suite_id,
            wire_id: new_wire_id,
        }],
    );
    assert_eq!(suite_snapshot(&ctrl).wires.len(), init_wire_count);

    // 5. Four 1-step Undo operations cleanly unwind disconnect -> connect -> move -> add node.
    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        suite_snapshot(&ctrl).wires.len(),
        init_wire_count + 1,
        "Undo 1 must revert DisconnectGraphPorts"
    );

    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        suite_snapshot(&ctrl).wires.len(),
        init_wire_count,
        "Undo 2 must revert ConnectGraphPorts"
    );

    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    let pos_after_undo_move = suite_snapshot(&ctrl)
        .node_positions
        .get(&new_node_id)
        .copied()
        .expect("node position after undoing move");
    assert!(
        (pos_after_undo_move.x() - 240.0).abs() < 0.01
            && (pos_after_undo_move.y() - 120.0).abs() < 0.01,
        "Undo 3 must revert MoveGraphNode back to (240, 120), got ({}, {})",
        pos_after_undo_move.x(),
        pos_after_undo_move.y()
    );

    dispatch_and_sync(&mut ctrl, &[V2Action::Undo]);
    assert_eq!(
        suite_snapshot(&ctrl).nodes.len(),
        init_node_count,
        "Undo 4 must revert AddGraphNode"
    );

    eprintln!(
        "[p2_mod_graph] suite_id={suite_id} init_nodes={init_node_count} init_wires={init_wire_count} src=({src_node:?},{src_port}) -> add/move/connect/disconnect + 4x 1-step Undo OK"
    );
}

#[test]
fn p2_wired_launcher_settings_custom_theme_and_docked_editors() {
    let dir = TempDir::new("p2-wired-ui");
    let mut ctrl = make_reference_controller(&dir, "ref_proj");
    let mut now_s = 0.0_f64;

    let step_frame = |c: &mut V2Controller, events: &[InputEvent], t: &mut f64| {
        *t += f64::from(DEFAULT_DT);
        c.step_logical(DEFAULT_W, DEFAULT_H, DEFAULT_SCALE, DEFAULT_DT, events, *t)
    };

    // -------------------------------------------------------------------------
    // 1. Launcher open + frame + LaunchLauncherSlot / LaunchLauncherScene / StopLauncherTrack
    // -------------------------------------------------------------------------
    ctrl.workbench_mut().launcher_open = true;
    let launcher_step = step_frame(&mut ctrl, &[], &mut now_s);
    assert!(
        !launcher_step.frame.frame.base.commands().is_empty(),
        "launcher frame should produce draw commands"
    );
    assert!(
        !ctrl.vm().launcher.slots.is_empty() && !ctrl.vm().launcher.scenes.is_empty(),
        "reference project launcher must expose populated slots & scenes (slots={}, scenes={})",
        ctrl.vm().launcher.slots.len(),
        ctrl.vm().launcher.scenes.len()
    );

    let first_slot = ctrl.vm().launcher.slots[0].clone();
    dispatch_and_sync(
        &mut ctrl,
        &[
            V2Action::LaunchLauncherSlot {
                track_id: first_slot.track_id,
                scene: first_slot.scene,
            },
            V2Action::LaunchLauncherScene(first_slot.scene),
            V2Action::StopLauncherTrack(first_slot.track_id),
            V2Action::StopAllLauncherClips,
            V2Action::Stop,
        ],
    );
    let _ = pump_ctrl_until(&mut ctrl, Duration::from_secs(1), |c| {
        c.studio().audio().is_none_or(|s| !s.playing)
    });
    assert!(
        ctrl.last_error().is_none(),
        "launcher actions must execute cleanly without error: {:?}",
        ctrl.last_error()
    );

    // -------------------------------------------------------------------------
    // 2. Settings (Preferences -> Theme tab) + Custom Theme JSON import
    // -------------------------------------------------------------------------
    dispatch_and_sync(&mut ctrl, &[V2Action::OpenSettings(SettingsTab::Theme)]);
    let settings_step = step_frame(&mut ctrl, &[], &mut now_s);
    assert!(
        matches!(
            ctrl.workbench().active_dialog,
            Some(ShellDialogSlot::Preferences { .. })
        ),
        "Preferences dialog must be open"
    );
    assert_eq!(
        ctrl.workbench().settings_state.tab,
        SettingsTab::Theme,
        "Preferences dialog must be on SettingsTab::Theme"
    );
    assert!(
        !settings_step.frame.frame.base.commands().is_empty(),
        "Preferences Theme tab frame must render cleanly"
    );

    let theme_path = aluminum_theme_fixture_path();
    let expected_palette = load_aluminum_palette();
    dispatch_and_sync(
        &mut ctrl,
        &[V2Action::ImportCustomTheme {
            path: Some(theme_path),
        }],
    );
    let _ = step_frame(&mut ctrl, &[], &mut now_s);
    assert!(
        ctrl.last_error().is_none(),
        "ImportCustomTheme errored: {:?}",
        ctrl.last_error()
    );
    assert!(
        ctrl.workbench().workspace.custom_palette.is_some(),
        "workspace.custom_palette must be populated after ImportCustomTheme"
    );
    let active_pal = ctrl.workbench().workspace.active_palette();
    assert_eq!(
        active_pal, expected_palette,
        "active_palette() must match anodized_aluminum.json"
    );
    assert_eq!(
        active_pal.desk,
        Color::rgb(0xCD, 0xD3, 0xDA),
        "anodized_aluminum.json desk surface must be #CDD3DA"
    );

    // Close modal dialog so keyboard shortcuts (Shift+Enter) reach the shell.
    ctrl.workbench_mut().close_dialog();
    let _ = step_frame(&mut ctrl, &[], &mut now_s);

    // -------------------------------------------------------------------------
    // 3. Docked MIDI PianoRoll in Arrange view + Shift+Enter Edit <-> Arrange toggle
    // -------------------------------------------------------------------------
    let midi_clip = ctrl
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Midi)
        .expect("reference project must contain a MIDI clip")
        .clone();
    dispatch_and_sync(
        &mut ctrl,
        &[
            V2Action::SelectTrack(midi_clip.track_id),
            V2Action::SelectClip(midi_clip.id),
        ],
    );
    {
        let ws = &mut ctrl.workbench_mut().workspace;
        ws.bottom_open = true;
        ws.bottom_tab = BottomTab::Clip;
        ws.bottom_height = 280.0;
    }
    let docked_pr_step = step_frame(&mut ctrl, &[], &mut now_s);
    assert_eq!(
        ctrl.vm().view_mode,
        ViewMode::Arrange,
        "docked PianoRoll must render while in ViewMode::Arrange"
    );
    assert!(
        ctrl.workbench()
            .hit_stack()
            .get(piano_roll::ID_PR_GRID)
            .is_some(),
        "docked PianoRoll must register ID_PR_GRID hit region in BottomTab::Clip"
    );
    assert!(!docked_pr_step.frame.frame.base.commands().is_empty());

    // Shift+Enter toggles Arrange -> Edit -> Arrange.
    let shift_enter = [InputEvent::Key {
        key: Key::Enter,
        mods: Modifiers {
            shift: true,
            ..Default::default()
        },
    }];
    let _ = step_frame(&mut ctrl, &shift_enter, &mut now_s);
    assert_eq!(
        ctrl.vm().view_mode,
        ViewMode::Edit,
        "Shift+Enter must toggle Arrange -> Edit"
    );
    let _ = step_frame(&mut ctrl, &shift_enter, &mut now_s);
    assert_eq!(
        ctrl.vm().view_mode,
        ViewMode::Arrange,
        "Shift+Enter must toggle Edit -> Arrange"
    );

    // -------------------------------------------------------------------------
    // 4. Docked Audio Clip Preview Strip (`ID_CLIP_DOCK_PREVIEW_STRIP`) click -> SetPlayheadTick
    // -------------------------------------------------------------------------
    let audio_clip = ctrl
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Audio && c.length_ticks > 100.0)
        .expect("reference project must contain an Audio clip")
        .clone();
    dispatch_and_sync(
        &mut ctrl,
        &[
            V2Action::SelectTrack(audio_clip.track_id),
            V2Action::SelectClip(audio_clip.id),
            V2Action::SetPlayheadTick(0.0),
        ],
    );
    {
        let ws = &mut ctrl.workbench_mut().workspace;
        ws.bottom_open = true;
        ws.bottom_tab = BottomTab::Clip;
        ws.bottom_height = 280.0;
    }
    let _ = step_frame(&mut ctrl, &[], &mut now_s);

    let strip_rect = ctrl
        .workbench()
        .hit_stack()
        .get(ID_CLIP_DOCK_PREVIEW_STRIP)
        .expect("audio clip in BottomTab::Clip must register ID_CLIP_DOCK_PREVIEW_STRIP hit")
        .rect;
    assert!(
        strip_rect.width > 40.0 && strip_rect.height > 20.0,
        "preview strip rect should be non-degenerate: {strip_rect:?}"
    );

    let click_pos = Point::new(strip_rect.x + strip_rect.width * 0.6, strip_rect.center().y);
    let t0 = now_s + 0.01;
    // Deliver PointerDown on one frame and PointerUp on the next frame (realistic interactive
    // click cadence; also note same-frame down+up hits a ordering quirk where
    // filter_w2_4_ui_events reads last_press_pos before dispatch_ui_events records UiEvent::Press).
    let down_events = [
        InputEvent::PointerMove {
            pos: click_pos,
            time: t0,
        },
        InputEvent::PointerDown {
            pos: click_pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: t0 + 0.01,
        },
    ];
    now_s = t0 + 0.02;
    let _ = step_frame(&mut ctrl, &down_events, &mut now_s);
    let up_events = [InputEvent::PointerUp {
        pos: click_pos,
        button: PointerButton::Primary,
        time: now_s + 0.01,
    }];
    let click_step = step_frame(&mut ctrl, &up_events, &mut now_s);
    let emitted_seek = click_step.frame.actions.iter().find_map(|a| match *a {
        V2Action::SetPlayheadTick(tick) => Some(tick),
        _ => None,
    });
    let expected_tick = (audio_clip.start_tick + 0.6 * audio_clip.length_ticks).round();
    let applied_tick = ctrl.studio().playhead_tick().0 as f64;

    eprintln!(
        "[p2_wired_ui] launcher_slots={}, theme_desk={:?}, preview_strip={strip_rect:?}, emitted_seek={emitted_seek:?}, applied_tick={applied_tick:.1} (expected~{expected_tick:.1})",
        ctrl.vm().launcher.slots.len(),
        active_pal.desk
    );

    assert!(
        emitted_seek.is_some(),
        "clicking ID_CLIP_DOCK_PREVIEW_STRIP must emit V2Action::SetPlayheadTick (actions={:?})",
        click_step.frame.actions
    );
    assert!(
        (applied_tick - expected_tick).abs() <= 40.0,
        "playhead tick must move to clicked fraction (~{expected_tick:.1}), got {applied_tick:.1}"
    );
}

mod graph_node_pointer_cases {
    use crate::harness::SilentE2eApp;
    use purloom_core::{DeviceId, NodePosition};
    use purloom_features::{device_dock, modular_graph, TrackKindVm, V2Action};
    use purloom_gfx::Point;
    use purloom_ui_core::{InputEvent, Key, Modifiers, Sense};

    fn fixture() -> (SilentE2eApp, DeviceId, DeviceId) {
        let mut app = SilentE2eApp::new_without_playback();
        app.set_viewport(1920, 1080, 1.);
        app.dispatch(&[V2Action::AddTrack {
            kind: TrackKindVm::Midi,
            name: Some("Node drag probe".into()),
        }]);
        app.dispatch(&[V2Action::AddDevice {
            track_id: app.vm().selected_track_id,
            kind: "purloom.wavetable-synth".into(),
        }]);
        let owner = DeviceId(app.vm().devices.last().expect("wavetable synth").id);
        let node = app
            .studio()
            .project()
            .device(owner)
            .and_then(|device| device.inner.as_deref())
            .expect("editable suite")
            .nodes[0]
            .id;
        assert_eq!(position(&app, owner, node), None);
        app.click_widget(device_dock::ID_DEV_GRAPH_TOGGLE_BASE.child(owner.0));
        assert_eq!(app.vm().open_device_graph_id, Some(owner.0));
        app.tick();
        (app, owner, node)
    }

    fn position(app: &SilentE2eApp, owner: DeviceId, node: DeviceId) -> Option<NodePosition> {
        let suite = app
            .studio()
            .project()
            .device(owner)
            .and_then(|device| device.inner.as_deref())
            .expect("editable suite still exists");
        assert!(suite.nodes.iter().any(|candidate| candidate.id == node));
        suite.node_positions.get(&node).copied()
    }

    fn header(app: &SilentE2eApp, node: DeviceId) -> Point {
        let id = modular_graph::ID_GRAPH_NODE_BASE.child(node.0);
        let point = app.require_hit(id).center();
        let hits = app.hit_stack();
        assert_eq!(hits.hit(point, Sense::CLICK).map(|hit| hit.id), Some(id));
        assert_eq!(hits.hit(point, Sense::DRAG).map(|hit| hit.id), Some(id));
        point
    }

    fn move_while_held(app: &mut SilentE2eApp, owner: DeviceId, node: DeviceId) -> Point {
        let original = app
            .vm()
            .device_graph(owner.0)
            .and_then(|graph| graph.nodes.iter().find(|n| n.id == node.0))
            .map(|n| (n.x, n.y))
            .expect("visible graph node");
        let from = header(app, node);
        let to = Point::new(from.x + 40., from.y + 24.);
        app.drag_hold_from_to(from, to, Modifiers::default());
        let moved = position(app, owner, node).expect("live drag must reach the project");
        assert!(
            (moved.x() - original.0).abs() > 1. && (moved.y() - original.1).abs() > 1.,
            "drag did not move node from {original:?}: {moved:?}"
        );
        assert!(
            app.studio().history().has_open_group(),
            "drag did not open history"
        );
        to
    }

    #[test]
    fn click_does_nothing_and_drag_end_is_one_undoable_position() {
        let (mut app, owner, node) = fixture();
        let undo = app.studio().history().undo_len();
        let at = header(&app, node);
        app.click_point(at);
        assert_eq!(position(&app, owner, node), None);
        assert!(!app.studio().history().has_open_group());
        assert_eq!(app.studio().history().undo_len(), undo);

        let to = move_while_held(&mut app, owner, node);
        let moved = position(&app, owner, node);
        app.pointer_up(to);
        assert_eq!(position(&app, owner, node), moved);
        assert!(!app.studio().history().has_open_group());
        assert_eq!(app.studio().history().undo_len(), undo + 1);
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(position(&app, owner, node), None);
        assert_eq!(app.studio().history().undo_len(), undo);
    }

    #[test]
    fn cancel_after_hiding_the_graph_releases_the_held_edit() {
        hide_during_node_drag(true);
    }

    #[test]
    fn release_after_hiding_the_graph_cannot_trap_the_old_edit() {
        hide_during_node_drag(false);
    }

    fn hide_during_node_drag(cancel: bool) {
        let (mut app, owner, node) = fixture();
        let undo = app.studio().history().undo_len();
        let to = move_while_held(&mut app, owner, node);
        app.press_key(
            Key::Enter,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        app.tick();
        assert!(app
            .hit_stack()
            .get(modular_graph::ID_GRAPH_NODE_BASE.child(node.0))
            .is_none());
        if cancel {
            app.tick_events(&[InputEvent::PointerCancel]);
        } else {
            app.pointer_up(to);
        }
        assert!(
            !app.studio().history().has_open_group(),
            "the graph disappeared but its gesture is still blocking edits"
        );
        assert_eq!(position(&app, owner, node), None);
        app.pointer_up(to);
        assert_eq!(app.studio().history().undo_len(), undo);
    }

    fn assert_cancel(event: InputEvent) {
        let (mut app, owner, node) = fixture();
        let undo = app.studio().history().undo_len();
        let dirty = app.studio().is_dirty();
        let committed_end = move_while_held(&mut app, owner, node);
        let committed_position = position(&app, owner, node);
        app.pointer_up(committed_end);
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(position(&app, owner, node), None);
        assert_eq!(app.studio().history().undo_len(), undo);
        assert!(app.studio().can_redo());

        let to = move_while_held(&mut app, owner, node);
        app.tick_events(&[event]);
        assert!(
            !app.studio().history().has_open_group(),
            "{event:?} left the node edit open"
        );
        assert_eq!(
            position(&app, owner, node),
            None,
            "{event:?} did not restore auto layout"
        );
        assert_eq!(app.studio().history().undo_len(), undo);
        assert_eq!(app.studio().is_dirty(), dirty);
        app.pointer_up(to);
        assert_eq!(position(&app, owner, node), None);
        assert!(!app.studio().history().has_open_group());
        assert_eq!(app.studio().history().undo_len(), undo);

        assert!(app.studio().can_redo(), "{event:?} erased the parked redo");
        app.dispatch(&[V2Action::Redo]);
        assert_eq!(position(&app, owner, node), committed_position);
    }

    #[test]
    fn pointer_cancel_restores_auto_layout_without_an_undo_entry() {
        assert_cancel(InputEvent::PointerCancel);
    }

    #[test]
    fn escape_restores_auto_layout_without_an_undo_entry() {
        assert_cancel(InputEvent::Key {
            key: Key::Escape,
            mods: Modifiers::default(),
        });
    }
}
