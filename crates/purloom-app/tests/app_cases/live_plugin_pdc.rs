use crate::e2e_r2_support::{HeadlessStudio, MS, WATCHDOG};

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use purloom_app::studio::Request;
use purloom_app::v2_sync::{sync_from_studio, V2SyncState};
use purloom_app::PlaybackPort;
use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
use purloom_core::{Command, EdgeFadeMode, EdgeFades, Tick, TrackId};
use purloom_engine::{
    make_mock_descriptor, HostedPluginSlot, ParamModEvent, PluginError, PluginEvent, PluginFormat,
    PluginInstance,
};
use purloom_features::StudioViewModel;

const RATE: u32 = 48_000;
const IMPULSE_FRAME: usize = 1024;
const CLIP_FRAMES: usize = 2048;

/// Stereo delay plugin whose latency can be changed dynamically via an atomic handle.
struct DynamicDelayPlugin {
    latency: Arc<AtomicU32>,
    ring_l: Vec<f32>,
    ring_r: Vec<f32>,
    write: usize,
}

impl DynamicDelayPlugin {
    fn new(latency: Arc<AtomicU32>) -> Self {
        let cap = 1024;
        Self {
            latency,
            ring_l: vec![0.0; cap],
            ring_r: vec![0.0; cap],
            write: 0,
        }
    }
}

impl PluginInstance for DynamicDelayPlugin {
    fn latency_frames(&self) -> u32 {
        self.latency.load(Ordering::Acquire)
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        _events: &[PluginEvent],
        _mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        let frames = audio_out
            .first()
            .map_or(0, |ch| ch.len())
            .min(audio_in.first().map_or(0, |ch| ch.len()));
        let delay = (self.latency.load(Ordering::Acquire) as usize).min(self.ring_l.len() - 1);
        let cap = self.ring_l.len();
        let in_l = audio_in[0];
        let in_r = audio_in.get(1).copied().unwrap_or(in_l);
        for i in 0..frames {
            self.ring_l[self.write] = in_l[i];
            self.ring_r[self.write] = in_r[i];
            let read = (self.write + cap - delay) % cap;
            audio_out[0][i] = self.ring_l[read];
            if let Some(out_r) = audio_out.get_mut(1) {
                out_r[i] = self.ring_r[read];
            }
            self.write = (self.write + 1) % cap;
        }
        Ok(())
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        Ok(Vec::new())
    }

    fn load_opaque_state(&mut self, _bytes: &[u8]) -> Result<(), PluginError> {
        Ok(())
    }

    fn open_editor(
        &mut self,
        _parent: purloom_plugin_host::RawWindowHandle,
        _scale: f32,
    ) -> Result<(), PluginError> {
        Ok(())
    }

    fn close_editor(&mut self) {}
}

fn setup_two_track_impulse_studio(tag: &str) -> (HeadlessStudio, TrackId, TrackId) {
    let mut hs = HeadlessStudio::new(tag, RATE);
    let proj_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: proj_dir.clone(),
    });
    hs.idle();

    let applied_fades = hs.studio.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        mode: EdgeFadeMode::OnDemand,
    }));
    assert!(applied_fades.changed);

    let mut impulse = vec![0.0_f32; CLIP_FRAMES];
    impulse[IMPULSE_FRAME] = 0.5;
    let wav_path = hs.temp.join("impulse.wav");
    fs::write(
        &wav_path,
        encode_wav(&impulse, 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let imp = import_wav_into(&proj_dir, &wav_path, hs.studio.project()).unwrap();
    assert!(hs.studio.commit(imp.add_asset()).changed);
    let asset = *hs.studio.project().assets().keys().next().unwrap();

    let track_wet = TrackId(
        hs.studio
            .commit(Command::AddTrack {
                name: "Wet".to_owned(),
            })
            .changes
            .created[0],
    );
    let track_dry = TrackId(
        hs.studio
            .commit(Command::AddTrack {
                name: "Dry".to_owned(),
            })
            .changes
            .created[0],
    );
    for track in [track_wet, track_dry] {
        let added = hs.studio.commit(Command::AddClip {
            track,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: CLIP_FRAMES as i64,
        });
        assert!(added.changed);
    }

    hs.settle_audio();
    (hs, track_wet, track_dry)
}

fn wait_for_plan_version(hs: &mut HeadlessStudio, min_version: u64) {
    let port = hs.port();
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    loop {
        port.advance(60 * MS);
        hs.poll();
        let stats = port.live.borrow().stats();
        let compiling = hs.studio.audio().is_some_and(|a| a.compiling);
        if stats.plan_version >= min_version && !compiling {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "stalled waiting for plan_version >= {min_version} (got {}, compiling={compiling})",
            stats.plan_version
        );
        thread::yield_now();
    }
    // Render one block so the swapped plan is active on the audio thread.
    port.render(512);
    hs.poll();
}

fn render_from_start(hs: &mut HeadlessStudio, total_frames: usize) -> Vec<f32> {
    let port = hs.port();
    // Settle transport into Stopped so Seek(0)+Play begins at exact buffer frame 0.
    port.live.borrow_mut().stop();
    port.advance(10 * MS);
    let _ = port.render(512);
    hs.poll();

    port.live.borrow_mut().play_from(Tick(0));
    let mut out = Vec::with_capacity(total_frames * 2);
    while out.len() < total_frames * 2 {
        let chunk = ((total_frames * 2 - out.len()) / 2).min(512);
        port.advance(10 * MS);
        out.extend(port.render(chunk));
        hs.poll();
    }
    out
}

fn impulse_peak_frames(stereo: &[f32], threshold: f32) -> Vec<(usize, f32)> {
    stereo
        .chunks_exact(2)
        .enumerate()
        .filter_map(|(idx, ch)| {
            let amp = ch[0].abs().max(ch[1].abs());
            (amp >= threshold).then_some((idx, amp))
        })
        .collect()
}

#[test]
fn live_external_plugin_pdc_aligns_parallel_track_and_updates_summary_and_v2_sync() {
    let (mut hs, track_wet, track_dry) = setup_two_track_impulse_studio("live-plugin-pdc-64");
    let before_version = hs.port().live.borrow().stats().plan_version;

    let latency_ctl = Arc::new(AtomicU32::new(64));
    let desc = make_mock_descriptor(901, "com.purloom.test.delay64", PluginFormat::Clap, 64);
    let plugin = Box::new(DynamicDelayPlugin::new(Arc::clone(&latency_ctl)));
    let slot = HostedPluginSlot::new(901, track_wet.0, 1, desc, RATE, 1024, plugin);
    hs.studio.attach_external_plugin_slot(track_wet, slot);

    // Live playback must recompile with the new 64-frame external plugin latency.
    wait_for_plan_version(&mut hs, before_version + 1);

    // 1. GraphCompileSummary must reflect 64-frame PDC latency and 64-frame compensation on Track 2.
    let summary = hs.studio.graph_compile_summary().unwrap();
    assert_eq!(summary.total_pdc_latency_frames, 64);
    let wet_sum = summary
        .tracks
        .iter()
        .find(|t| t.track == track_wet)
        .unwrap();
    let dry_sum = summary
        .tracks
        .iter()
        .find(|t| t.track == track_dry)
        .unwrap();
    assert_eq!(wet_sum.intrinsic_latency_frames, 64);
    assert_eq!(wet_sum.pdc_compensation_frames, 0);
    assert_eq!(dry_sum.intrinsic_latency_frames, 0);
    assert_eq!(dry_sum.pdc_compensation_frames, 64);

    // 2. v2_sync must report 64 frames across total, per-track, and UI labels.
    let mut sync = V2SyncState::default();
    let mut vm = StudioViewModel::empty(None);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.0);
    assert_eq!(sync.total_pdc_latency_frames(), 64);
    assert_eq!(sync.track_pdc_frames(track_wet.0), (64, 0));
    assert_eq!(sync.track_pdc_frames(track_dry.0), (0, 64));
    assert_eq!(sync.plugin_pdc_frames(901), 64);
    assert!(
        vm.audio_summary.device_name.contains("PDC 1.3 ms"),
        "expected audio summary to show PDC 1.3 ms, got {:?}",
        vm.audio_summary.device_name
    );

    // 3. Live playback must align both tracks to frame IMPULSE_FRAME + 64 with a single summed peak.
    let rendered = render_from_start(&mut hs, CLIP_FRAMES);
    let peaks = impulse_peak_frames(&rendered, 0.25);
    assert_eq!(
        peaks.len(),
        1,
        "parallel tracks must align to a single constructive impulse peak, got {peaks:?}"
    );
    assert_eq!(
        peaks[0].0,
        IMPULSE_FRAME + 64,
        "aligned impulse must arrive at frame {}",
        IMPULSE_FRAME + 64
    );
    assert!(
        peaks[0].1 > 0.70,
        "constructive sum of both 0.5 impulses must exceed 0.70, got {}",
        peaks[0].1
    );
}

#[test]
fn dynamic_external_plugin_latency_change_realigns_live_pdc_and_detach_clears_it() {
    let (mut hs, track_wet, track_dry) = setup_two_track_impulse_studio("live-plugin-pdc-dyn");
    let initial_version = hs.port().live.borrow().stats().plan_version;

    let latency_ctl = Arc::new(AtomicU32::new(64));
    let desc = make_mock_descriptor(902, "com.purloom.test.delay-dyn", PluginFormat::Vst3, 64);
    let plugin = Box::new(DynamicDelayPlugin::new(Arc::clone(&latency_ctl)));
    let slot = HostedPluginSlot::new(902, track_wet.0, 1, desc, RATE, 1024, plugin);
    hs.studio.attach_external_plugin_slot(track_wet, slot);
    wait_for_plan_version(&mut hs, initial_version + 1);

    let mut sync = V2SyncState::default();
    let mut vm = StudioViewModel::empty(None);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.0);
    assert_eq!(sync.total_pdc_latency_frames(), 64);

    // Dynamically change plugin latency from 64 -> 128 frames while running.
    let before_dyn_version = hs.port().live.borrow().stats().plan_version;
    latency_ctl.store(128, Ordering::Release);
    // Run one audio block so HostedPluginSlot observes the updated latency and publishes it to the monitor.
    {
        let port = hs.port();
        port.live.borrow_mut().play_from(Tick(0));
        port.advance(10 * MS);
        port.render(512);
    }
    wait_for_plan_version(&mut hs, before_dyn_version + 1);

    // Summary & v2_sync must update to 128 frames without any project edit.
    let summary = hs.studio.graph_compile_summary().unwrap();
    assert_eq!(summary.total_pdc_latency_frames, 128);
    assert_eq!(
        summary
            .tracks
            .iter()
            .find(|t| t.track == track_dry)
            .unwrap()
            .pdc_compensation_frames,
        128
    );
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.1);
    assert_eq!(sync.total_pdc_latency_frames(), 128);
    assert_eq!(sync.track_pdc_frames(track_wet.0), (128, 0));
    assert_eq!(sync.track_pdc_frames(track_dry.0), (0, 128));
    assert_eq!(sync.plugin_pdc_frames(902), 128);

    // Flush the old delay buffer & render from start: aligned impulse now lands at IMPULSE_FRAME + 128.
    let _ = render_from_start(&mut hs, 512);
    let rendered_128 = render_from_start(&mut hs, CLIP_FRAMES);
    let peaks_128 = impulse_peak_frames(&rendered_128, 0.25);
    assert_eq!(
        peaks_128.len(),
        1,
        "after 64->128 dynamic change, parallel tracks must re-align to one peak: {peaks_128:?}"
    );
    assert_eq!(peaks_128[0].0, IMPULSE_FRAME + 128);
    assert!(peaks_128[0].1 > 0.70);

    // Detach plugin: PDC returns to 0 and impulse aligns at IMPULSE_FRAME.
    let before_detach_version = hs.port().live.borrow().stats().plan_version;
    assert!(hs.studio.remove_external_plugin(902));
    wait_for_plan_version(&mut hs, before_detach_version + 1);

    let summary_after = hs.studio.graph_compile_summary().unwrap();
    assert_eq!(summary_after.total_pdc_latency_frames, 0);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.2);
    assert_eq!(sync.total_pdc_latency_frames(), 0);
    assert_eq!(sync.track_pdc_frames(track_dry.0), (0, 0));

    let rendered_0 = render_from_start(&mut hs, CLIP_FRAMES);
    let peaks_0 = impulse_peak_frames(&rendered_0, 0.25);
    assert_eq!(
        peaks_0.len(),
        1,
        "after detach, tracks must align at 0 latency: {peaks_0:?}"
    );
    assert_eq!(peaks_0[0].0, IMPULSE_FRAME);
}
