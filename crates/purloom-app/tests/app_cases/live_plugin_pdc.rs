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
use purloom_core::{Command, EdgeFadeMode, EdgeFades, Tick, TrackId, TrackKind};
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
        let cap = 2048;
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
    setup_two_track_signal(tag, 0.0)
}

fn setup_two_track_signal(tag: &str, floor: f32) -> (HeadlessStudio, TrackId, TrackId) {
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

    let mut impulse = vec![floor; CLIP_FRAMES];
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
    hs.studio
        .attach_external_plugin_slot(track_wet, slot)
        .unwrap();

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
    hs.studio
        .attach_external_plugin_slot(track_wet, slot)
        .unwrap();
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

fn delay_slot(id: u64, track: TrackId, frames: u32) -> HostedPluginSlot {
    let descriptor = make_mock_descriptor(id, "com.purloom.test.delay", PluginFormat::Clap, frames);
    let plugin = Box::new(DynamicDelayPlugin::new(Arc::new(AtomicU32::new(frames))));
    HostedPluginSlot::new(id, track.0, 1, descriptor, RATE, 1024, plugin)
}

fn compare_delay_with_automated_fader(pan: bool, kind: TrackKind) {
    use purloom_audio_io::{AssetStore, WavReader, DEFAULT_BUDGET_BYTES};
    use purloom_core::{LanePoint, SendSpec, SendTap, Shape, Target, TrackMix};
    use purloom_engine::{
        export_project_with_inserts, ExportRange, ExportSettings, ModuleRegistry,
    };

    let (mut hs, wet, dry) = setup_two_track_signal("delivery-automated-delay", 0.2);
    let fader = if kind == TrackKind::AudioOrInstrument {
        wet
    } else {
        let applied = hs.studio.commit(Command::AddTrackWithKind {
            name: format!("{kind:?}"),
            kind,
            parent_group: None,
        });
        assert!(applied.changed);
        TrackId(applied.changes.created[0])
    };
    if kind == TrackKind::Group {
        for id in [wet, dry] {
            hs.commit(Command::SetTrackParent {
                id,
                parent: Some(fader),
            });
        }
    } else if kind == TrackKind::Return {
        hs.commit(Command::SetTrackMix {
            id: wet,
            mix: TrackMix {
                gain: 0.0,
                ..TrackMix::default()
            },
        });
        hs.commit(Command::SetTrackSends {
            id: wet,
            sends: vec![SendSpec {
                target: fader,
                gain: 1.0,
                tap: SendTap::PreFader,
                enabled: true,
            }],
        });
    }
    let (target, start, end) = if pan {
        (Target::Pan(fader), -0.85, 0.85)
    } else {
        (Target::Gain(fader), 0.1, 1.0)
    };
    let point = |tick, value| LanePoint {
        tick: Tick(tick),
        value,
        shape: Shape::Linear,
    };
    hs.commit(Command::AddLane {
        target,
        points: vec![point(0, start), point(80, end)],
    });
    let bounce = |workers, slots, range| {
        let mut bytes = Vec::new();
        let report = export_project_with_inserts(
            hs.studio.project(),
            &mut AssetStore::new(hs.temp.join("song"), DEFAULT_BUDGET_BYTES),
            &ModuleRegistry::builtin(),
            RATE,
            &ExportSettings {
                range,
                format: OutputFormat::Float32,
                dither: Some(Dither::None),
                ..ExportSettings::default()
            },
            workers,
            slots,
            &mut bytes,
        )
        .unwrap();
        let mut wav = WavReader::new(std::io::Cursor::new(bytes)).unwrap();
        let mut samples = vec![0.0; report.frames as usize * 2];
        assert_eq!(wav.read_frames(&mut samples).unwrap() as u64, report.frames);
        assert_eq!(impulse_peak_frames(&samples, 0.45).len(), 1);
        assert!(samples[0] > 0.01 && samples[1] > 0.01);
        samples
    };
    for range in [
        ExportRange::Arrangement,
        ExportRange::Ticks(Tick(9)..Tick(75)),
    ] {
        let expected = bounce(1, Vec::new(), range.clone());
        for (workers, latency, both) in [
            (1, 64, false),
            (3, 73, false),
            (1, 73, true),
            (3, 64, true),
            (1, 1301, false),
        ] {
            let mut inserts = vec![delay_slot(901, wet, latency)];
            if both {
                inserts.push(delay_slot(902, dry, latency));
                if fader != wet {
                    inserts.push(delay_slot(903, fader, 19));
                }
            }
            let actual = bounce(workers, inserts, range.clone());
            assert_eq!(actual.len(), expected.len());
            let delta = actual
                .iter()
                .zip(&expected)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(delta < 1e-6, "insert shifted the fader relative to its audio: pan={pan}, kind={kind:?}, workers={workers}, latency={latency}, both={both}, range={range:?}, max delta={delta}");
        }
    }
}

#[test]
fn delivery_pdc_preserves_linear_gain_at_the_source_frame() {
    compare_delay_with_automated_fader(false, TrackKind::AudioOrInstrument);
}

#[test]
fn delivery_pdc_preserves_linear_pan_at_the_source_frame() {
    compare_delay_with_automated_fader(true, TrackKind::AudioOrInstrument);
}

#[test]
fn delivery_pdc_preserves_master_pan_after_delayed_tracks_converge() {
    compare_delay_with_automated_fader(true, TrackKind::Master);
}

#[test]
fn delivery_pdc_preserves_group_gain_after_delayed_tracks_converge() {
    compare_delay_with_automated_fader(false, TrackKind::Group);
}

#[test]
fn delivery_pdc_preserves_return_pan_on_a_delayed_pre_fader_send() {
    compare_delay_with_automated_fader(true, TrackKind::Return);
}

fn attach_delay(hs: &mut HeadlessStudio, wet: TrackId) {
    let version = hs.port().live.borrow().stats().plan_version;
    hs.studio
        .attach_external_plugin_slot(wet, delay_slot(901, wet, 64))
        .unwrap();
    wait_for_plan_version(hs, version + 1);
}

fn assert_aligned(hs: &mut HeadlessStudio, delay: usize) {
    let peaks = impulse_peak_frames(&render_from_start(hs, CLIP_FRAMES), 0.25);
    assert_eq!(peaks.len(), 1, "split impulses: {peaks:?}");
    assert_eq!(peaks[0].0, IMPULSE_FRAME + delay);
    assert!(peaks[0].1 > 0.70, "missing track: {peaks:?}");
}

fn saturate_swaps(hs: &HeadlessStudio, dry: TrackId) {
    let port = hs.port();
    let mut live = port.live.borrow_mut();
    live.set_bus_plugins(dry.0, Vec::new()).unwrap();
    for _ in 0..64 {
        if live.set_bus_plugins(dry.0, Vec::new()).is_err() {
            return;
        }
    }
    panic!("expected the undrained engine queue to reject a swap");
}

#[test]
fn rejected_attach_keeps_studio_and_next_plan_free_of_phantom_compensation() {
    let (mut hs, wet, dry) = setup_two_track_impulse_studio("live-plugin-queue-full");
    saturate_swaps(&hs, dry);
    hs.studio
        .attach_external_plugin_slot(wet, delay_slot(901, wet, 64))
        .unwrap_err();
    hs.port().render(512);
    hs.poll();
    let version = hs.port().live.borrow().stats().plan_version;
    hs.commit(Command::AddTrack {
        name: "Extra".to_owned(),
    });
    wait_for_plan_version(&mut hs, version + 1);
    assert_aligned(&mut hs, 0);
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert_eq!(
        hs.studio
            .graph_compile_summary()
            .unwrap()
            .total_pdc_latency_frames,
        0
    );
}

#[test]
fn rejected_removal_preserves_the_original_slot_until_retry() {
    let (mut hs, wet, dry) = setup_two_track_impulse_studio("live-plugin-remove-full");
    attach_delay(&mut hs, wet);
    saturate_swaps(&hs, dry);
    assert!(!hs.studio.remove_external_plugin(901));
    assert_eq!(hs.studio.external_plugin_slot_latencies()[&901], (wet, 64));
    hs.port().render(512);
    hs.poll();
    let version = hs.port().live.borrow().stats().plan_version;
    hs.commit(Command::AddTrack {
        name: "Extra".to_owned(),
    });
    wait_for_plan_version(&mut hs, version + 1);
    assert_aligned(&mut hs, 64);
    assert!(hs.studio.remove_external_plugin(901));
    wait_for_plan_version(&mut hs, version + 2);
    assert_aligned(&mut hs, 0);
}

#[test]
fn new_track_rejects_attachment_until_its_bus_is_installed() {
    let (mut hs, _, _) = setup_two_track_impulse_studio("live-plugin-new-bus");
    let version = hs.port().live.borrow().stats().plan_version;
    let added = hs.commit(Command::AddTrack {
        name: "New".to_owned(),
    });
    let track = TrackId(added.changes.created[0]);
    hs.studio
        .attach_external_plugin_slot(track, delay_slot(901, track, 64))
        .unwrap_err();
    assert!(hs.studio.external_plugin_status(901).is_none());
    wait_for_plan_version(&mut hs, version + 1);
    assert_aligned(&mut hs, 0);
    hs.studio
        .attach_external_plugin_slot(track, delay_slot(901, track, 64))
        .unwrap();
    assert_eq!(
        hs.studio.external_plugin_slot_latencies()[&901],
        (track, 64)
    );
}

#[test]
fn inserting_another_slot_does_not_displace_the_track_effect() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-occupied");
    attach_delay(&mut hs, wet);
    let error = hs
        .studio
        .attach_external_plugin_slot(wet, delay_slot(902, wet, 128))
        .unwrap_err();
    assert!(matches!(error, PluginError::Unsupported(_)));
    hs.studio
        .attach_external_plugin_slot(wet, delay_slot(901, wet, 128))
        .unwrap_err();
    assert!(hs.studio.external_plugin_status(902).is_none());
    assert_eq!(hs.studio.external_plugin_slot_latencies()[&901], (wet, 64));
    assert_aligned(&mut hs, 64);
}

#[test]
fn save_as_keeps_effects_and_reads_the_new_media_folder() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-save-as");
    attach_delay(&mut hs, wet);
    hs.studio.save_as(hs.temp.join("copy")).unwrap();
    fs::rename(hs.temp.join("song"), hs.temp.join("moved")).unwrap();
    hs.settle_audio();
    assert_aligned(&mut hs, 64);

    let version = hs.port().live.borrow().stats().plan_version;
    let mut impulse = vec![0.0_f32; CLIP_FRAMES];
    impulse[512] = 0.6;
    let wav = hs.temp.join("fresh.wav");
    fs::write(
        &wav,
        encode_wav(&impulse, 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let fresh = import_wav_into(&hs.temp.join("copy"), &wav, hs.studio.project()).unwrap();
    let asset = purloom_core::AssetId(hs.commit(fresh.add_asset()).changes.created[0]);
    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Fresh".to_owned(),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddClip {
        track,
        asset,
        start: Tick(0),
        source_offset: 0,
        source_frames: CLIP_FRAMES as i64,
    });
    wait_for_plan_version(&mut hs, version + 1);
    let peaks = impulse_peak_frames(&render_from_start(&mut hs, CLIP_FRAMES), 0.25);
    assert_eq!(
        peaks.iter().map(|p| p.0).collect::<Vec<_>>(),
        [512 + 64, IMPULSE_FRAME + 64]
    );
}

#[test]
fn opening_another_project_with_the_same_track_id_drops_old_slots() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-switch");
    hs.studio.request(Request::Save);
    hs.idle();
    hs.studio.save_as(hs.temp.join("copy")).unwrap();
    hs.settle_audio();
    attach_delay(&mut hs, wet);
    hs.studio.request(Request::Open {
        folder: hs.temp.join("song"),
    });
    hs.idle();
    hs.settle_audio();
    assert_eq!(hs.studio.folder(), Some(hs.temp.join("song").as_path()));
    assert!(hs.studio.project().tracks().iter().any(|t| t.id == wet));
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert!(hs.studio.external_plugin_slot_latencies().is_empty());
    assert_eq!(
        hs.studio
            .graph_compile_summary()
            .unwrap()
            .total_pdc_latency_frames,
        0
    );
    assert_aligned(&mut hs, 0);
}

fn disconnect_delay(hs: &mut HeadlessStudio, wet: TrackId) {
    attach_delay(hs, wet);
    hs.port().advance(1200 * MS);
    assert!(hs.studio.restart_audio().message.is_none());
    hs.settle_audio();
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert!(hs.studio.external_plugin_slot_latencies().is_empty());
}

fn master_delivery(hs: &HeadlessStudio) -> purloom_app::ExportRequest {
    purloom_app::ExportRequest {
        output: hs.temp.join("master.wav"),
        engine_rate: RATE,
        rate: purloom_engine::ExportRate::Hz(RATE),
        format: OutputFormat::Float32,
        dither: Some(Dither::None),
        range: purloom_engine::ExportRange::Arrangement,
    }
}

fn assert_master_blocked(hs: &mut HeadlessStudio, slot: u64) {
    let request = master_delivery(hs);
    let output = request.output.clone();
    fs::write(&output, b"last approved mix").unwrap();
    let applied = hs.studio.start_export(request);
    let message = applied
        .message
        .expect("disconnected plug-in allowed a dry master");
    assert!(
        message.contains("失联")
            && message.contains(&slot.to_string())
            && message.contains("重新插入"),
        "{message}"
    );
    assert!(hs.studio.export_progress().is_none());
    assert_eq!(fs::read(&output).unwrap(), b"last approved mix");
}

#[test]
fn disconnected_plugin_blocks_master_before_publication() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("disconnected-master");
    disconnect_delay(&mut hs, wet);
    assert_master_blocked(&mut hs, 901);
}

#[test]
fn disconnected_plugin_only_blocks_prints_for_the_affected_track() {
    use purloom_app::studio::{BounceTarget, FreezeOptions, Studio};
    let (mut hs, wet, dry) = setup_two_track_impulse_studio("disconnected-print");
    disconnect_delay(&mut hs, wet);
    let print = |studio: &mut Studio, track| {
        studio.bounce_range_in_place(
            track,
            Tick(0),
            Tick(80),
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default()
                .with_sample_rate(RATE)
                .with_tail_seconds(0.0),
        )
    };
    let project = hs.studio.project().snapshot();
    let failure = print(&mut hs.studio, wet).unwrap_err().to_string();
    assert!(
        failure.contains("失联") && failure.contains("901"),
        "{failure}"
    );
    assert_eq!(hs.studio.project(), &project);
    let report = print(&mut hs.studio, dry).unwrap();
    assert_eq!(report.source_track_id, dry);
    assert!((report.peak - 0.5).abs() < 1e-6, "{report:?}");
}

#[test]
fn disconnected_plugin_retains_the_source_locator_in_interchange_reports() {
    use purloom_interchange::{LossDomain, LossSeverity};
    let (mut hs, wet, _) = setup_two_track_impulse_studio("disconnected-interchange");
    disconnect_delay(&mut hs, wet);
    let locator = format!("Track[{}].HostedPlugin[901]", wet.0);
    for report in [
        hs.studio
            .export_smf(&hs.temp.join("take.mid"), &Default::default())
            .unwrap(),
        hs.studio.export_ump_events(false).unwrap().1,
        hs.studio
            .export_dawproject(&hs.temp.join("take.dawproject"))
            .unwrap(),
    ] {
        let lost = report.items_in_domain(LossDomain::PluginState);
        assert_eq!(lost.len(), 1, "{report:?}");
        assert_eq!(lost[0].source_locator, locator);
        assert_eq!(lost[0].severity, LossSeverity::Dropped);
        assert!(lost[0].reason.contains("disconnected"), "{lost:?}");
    }
}

#[test]
fn disconnected_plugin_protects_freeze_and_note_prints_but_not_structural_edits() {
    use purloom_app::studio::{BounceTarget, FreezeError, FreezeOptions};
    use purloom_core::NewNote;
    let (mut hs, wet, dry) = setup_two_track_impulse_studio("lost-slot-in-place");
    let audio = hs.studio.project().clips_on_track(wet).next().unwrap().id;
    assert!(
        hs.studio
            .insert_factory_device("purloom.basic-synth", wet, None)
            .changed
    );
    let notes = hs
        .studio
        .create_note_clip(wet, Tick(120), Tick(240))
        .unwrap();
    hs.commit(Command::AddNotes {
        clip: notes,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(120),
            key: 60,
            velocity: 100,
        }],
    });
    hs.settle_audio();
    disconnect_delay(&mut hs, wet);
    let options = FreezeOptions::default().with_tail_seconds(0.0);
    let project = hs.studio.project().snapshot();
    let undo = hs.studio.history().undo_len();
    let freeze = hs.studio.freeze_track(wet, options);
    assert!(
        matches!(&freeze, Err(FreezeError::Render(msg)) if msg.contains("失联") && msg.contains("901")),
        "{freeze:?}"
    );
    let print = hs.studio.bounce_range_in_place(
        wet,
        Tick(120),
        Tick(360),
        BounceTarget::ReplaceOnTrack,
        options,
    );
    assert!(
        matches!(&print, Err(FreezeError::Render(msg)) if msg.contains("失联") && msg.contains("901")),
        "{print:?}"
    );
    let edit = hs.studio.consolidate_clips(&[notes, audio], None);
    assert!(
        !edit.changed
            && edit
                .message
                .as_deref()
                .is_some_and(|msg| msg.contains("失联") && msg.contains("901")),
        "{edit:?}"
    );
    assert_eq!(hs.studio.project(), &project);
    assert_eq!(hs.studio.history().undo_len(), undo);
    assert!(!hs.studio.is_track_frozen(wet));
    assert!(hs.studio.consolidate_clips(&[audio], None).changed);
    assert_eq!(hs.studio.project().note_clips(), project.note_clips());
    let rest = hs
        .studio
        .create_note_clip(wet, Tick(360), Tick(120))
        .unwrap();
    assert!(hs.studio.consolidate_clips(&[notes, rest], None).changed);
    assert_eq!(
        hs.studio
            .project()
            .track_note_clips(wet)
            .next()
            .unwrap()
            .notes()
            .len(),
        1
    );
    hs.studio.freeze_track(dry, options).unwrap();
}

#[test]
fn disconnected_plugin_acknowledgement_is_exact_even_after_slot_number_reuse() {
    use crate::e2e_r2_support::read_wav_f32;
    use purloom_interchange::LossDomain;
    let (mut hs, wet, dry) = setup_two_track_impulse_studio("ack-disconnected-slot");
    disconnect_delay(&mut hs, wet);
    assert!(!hs.studio.acknowledge_disconnected_plugin(dry, 901));
    assert!(!hs.studio.acknowledge_disconnected_plugin(wet, 902));
    disconnect_delay(&mut hs, dry);
    assert_eq!(hs.studio.disconnected_plugin_slots().count(), 2);
    assert!(hs.studio.acknowledge_disconnected_plugin(wet, 901));
    assert!(!hs.studio.acknowledge_disconnected_plugin(wet, 901));
    assert!(hs.studio.disconnected_plugin_slots().eq([(dry, 901)]));
    assert_master_blocked(&mut hs, 901);
    assert!(hs.studio.acknowledge_disconnected_plugin(dry, 901));
    assert!(hs.studio.disconnected_plugin_slots().next().is_none());
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert!(hs
        .studio
        .export_ump_events(false)
        .unwrap()
        .1
        .items_in_domain(LossDomain::PluginState)
        .is_empty());

    let request = master_delivery(&hs);
    let output = request.output.clone();
    assert!(hs.studio.start_export(request).message.is_none());
    hs.until("acknowledged dry master", |s| s.export_progress().is_none());
    let (_, pcm) = read_wav_f32(&output);
    assert_eq!(impulse_peak_frames(&pcm, 0.01), [(IMPULSE_FRAME, 1.0)]);
}

#[test]
fn disconnected_plugin_only_a_successful_reinsertion_on_that_track_clears_the_loss() {
    let (mut hs, wet, dry) = setup_two_track_impulse_studio("retry-disconnected-slot");
    disconnect_delay(&mut hs, wet);
    saturate_swaps(&hs, dry);
    hs.studio
        .attach_external_plugin_slot(wet, delay_slot(902, wet, 32))
        .unwrap_err();
    assert!(hs.studio.disconnected_plugin_slots().eq([(wet, 901)]));
    hs.port().render(512);
    hs.poll();
    attach_delay(&mut hs, dry);
    assert!(hs.studio.disconnected_plugin_slots().eq([(wet, 901)]));
    hs.studio
        .attach_external_plugin_slot(wet, delay_slot(902, wet, 32))
        .unwrap();
    assert!(hs.studio.disconnected_plugin_slots().next().is_none());
    assert!(!hs.studio.acknowledge_disconnected_plugin(wet, 901));
    assert_eq!(hs.studio.external_plugin_slot_latencies()[&902], (wet, 32));
    assert_eq!(hs.studio.external_plugin_slot_latencies()[&901], (dry, 64));
}

#[test]
fn disconnected_plugin_follows_track_undo_and_save_as_but_not_other_documents() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("undo-disconnected-slot");
    hs.studio.request(Request::Save);
    hs.idle();
    attach_delay(&mut hs, wet);
    assert!(hs.studio.remove_tracks(&[wet]).changed);
    assert!(hs.studio.project().track(wet).is_none());
    assert!(hs.studio.disconnected_plugin_slots().next().is_none());
    assert!(!hs.studio.acknowledge_disconnected_plugin(wet, 901));
    assert!(hs.studio.undo().changed);
    assert!(hs.studio.disconnected_plugin_slots().eq([(wet, 901)]));
    assert!(hs.studio.redo().changed);
    assert!(hs.studio.disconnected_plugin_slots().next().is_none());
    assert!(hs.studio.undo().changed);
    hs.settle_audio();
    hs.studio.save_as(hs.temp.join("copy")).unwrap();
    hs.settle_audio();
    assert!(hs.studio.disconnected_plugin_slots().eq([(wet, 901)]));
    assert_master_blocked(&mut hs, 901);

    hs.studio.request(Request::Open {
        folder: hs.temp.join("song"),
    });
    hs.idle();
    hs.settle_audio();
    assert_eq!(hs.studio.folder(), Some(hs.temp.join("song").as_path()));
    assert!(hs.studio.project().track(wet).is_some());
    assert!(hs.studio.disconnected_plugin_slots().next().is_none());
    disconnect_delay(&mut hs, wet);
    let project = hs.studio.project().snapshot();
    let statuses = hs.studio.statuses().clone();
    hs.studio
        .load_imported_project(project, statuses, hs.temp.join("copy"), "");
    assert!(hs.studio.project().track(wet).is_some());
    assert!(hs.studio.disconnected_plugin_slots().next().is_none());
}

#[cfg(target_os = "linux")]
mod missing_worker {
    use super::*;
    use crate::e2e_r2_support::read_wav_f32;
    use purloom_app::studio::{
        BounceTarget, FreezeError, FreezeOptions, NoticeKind, Studio, StudioEvent,
    };
    use purloom_engine::{PluginStatus, SupervisorConfig, WorkerPluginSpec};
    use purloom_plugin_host::resolve_worker_binary;
    use std::collections::BTreeMap;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::time::Duration;

    const SLOT: u64 = 903;
    const KEY: &str = "test.linked-worker.gain";

    fn unplug_worker(tag: &str) -> (HeadlessStudio, TrackId, PathBuf, PathBuf) {
        let (mut hs, wet, _) = setup_two_track_impulse_studio(tag);
        let binary = resolve_worker_binary(None).expect("build the purloom-plugin-worker binary");
        let link = hs.temp.join("temporary-gain-worker");
        symlink(&binary, &link).unwrap();
        hs.studio.configure_plugin_worker(
            SupervisorConfig::default()
                .with_worker_binary(&link)
                .with_process_timeout(Duration::from_secs(5)),
        );
        hs.studio
            .set_plugin_worker_spec(KEY, WorkerPluginSpec::Gain(0.25));
        let mut descriptor = make_mock_descriptor(SLOT, KEY, PluginFormat::Clap, 0);
        descriptor.supports_note_input = false;
        hs.studio
            .insert_external_plugin(SLOT, wet, descriptor)
            .unwrap();
        hs.settle_audio();
        assert_eq!(
            hs.studio.external_plugin_status(SLOT),
            Some(PluginStatus::Ready)
        );
        assert_eq!(fs::read_link(&link).unwrap(), binary);
        fs::remove_file(&link).unwrap();
        assert!(!link.try_exists().unwrap());
        assert!(binary.is_file());
        (hs, wet, binary, link)
    }

    #[test]
    fn missing_worker_rejects_an_unprocessed_print_and_restoring_only_the_link_recovers() {
        let (mut hs, wet, binary, link) = unplug_worker("print-without-worker");
        let folder = hs.studio.folder().unwrap().to_owned();
        let media = || {
            fs::read_dir(folder.join("media"))
                .unwrap()
                .map(|entry| {
                    let path = entry.unwrap().path();
                    (path.clone(), fs::read(path).unwrap())
                })
                .collect::<BTreeMap<_, _>>()
        };
        let history = |s: &Studio| {
            (
                s.revision(),
                s.history().undo_len(),
                s.history().redo_len(),
                s.is_dirty(),
                s.external_plugin_generation(SLOT),
            )
        };
        let print = |s: &mut Studio| {
            s.bounce_range_in_place(
                wet,
                Tick(0),
                Tick(80),
                BounceTarget::NewAudioTrack { name: None },
                FreezeOptions::default()
                    .with_sample_rate(RATE)
                    .with_tail_seconds(0.0),
            )
        };

        let project = hs.studio.project().snapshot();
        let statuses = hs.studio.statuses().clone();
        let edits = history(&hs.studio);
        let files = media();
        assert!(!files.is_empty());
        let failure = print(&mut hs.studio).unwrap_err();
        assert!(
            matches!(&failure, FreezeError::Render(text) if text.contains(KEY) && text.contains(link.to_string_lossy().as_ref())),
            "{failure:?}"
        );
        assert_eq!(hs.studio.project(), &project);
        assert_eq!(hs.studio.statuses(), &statuses);
        assert_eq!(history(&hs.studio), edits);
        assert!(media() == files, "the failed print changed project media");
        assert_eq!(
            hs.studio.external_plugin_status(SLOT),
            Some(PluginStatus::Ready)
        );

        symlink(binary, link).unwrap();
        let report = print(&mut hs.studio).unwrap();
        assert_ne!(report.target_track_id, wet);
        assert_eq!(report.replaced_clips, 0);
        let (spec, pcm) = read_wav_f32(&folder.join(report.rel_path));
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.frames),
            (2, RATE, 2000)
        );
        assert_eq!(pcm.len(), 4000);
        for (frame, pair) in pcm.chunks_exact(2).enumerate() {
            let expected = if frame == IMPULSE_FRAME { 0.125 } else { 0.0 };
            assert!(
                pair.iter().all(|sample| (*sample - expected).abs() < 1e-6),
                "frame {frame}: {pair:?}"
            );
        }
    }

    #[test]
    fn missing_worker_on_audio_rebuild_warns_about_the_actual_slot_and_binary() {
        let (mut hs, _, _, link) = unplug_worker("restart-without-worker");
        hs.events();
        hs.port().advance(1200 * MS);
        assert!(hs.studio.restart_audio().message.is_none());
        hs.settle_audio();
        let events = hs.events();
        assert!(
            events.iter().any(|event| matches!(event,
                StudioEvent::Notice { kind: NoticeKind::Warning, text }
                if text.contains(&SLOT.to_string()) && text.contains(link.to_string_lossy().as_ref())
            )),
            "{events:?}"
        );
        assert!(hs.studio.external_plugin_status(SLOT).is_none());
        assert!(hs.studio.external_plugin_slot_latencies().is_empty());
        assert_aligned(&mut hs, 0);
        assert_master_blocked(&mut hs, SLOT);
    }
}

#[test]
fn output_restart_without_a_custom_slot_recipe_clears_slot_and_delay_with_a_warning() {
    use purloom_app::studio::{NoticeKind, StudioEvent};

    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-reopen-failure");
    attach_delay(&mut hs, wet);
    hs.events();
    hs.port().advance(1200 * MS);
    assert!(hs.studio.restart_audio().message.is_none());
    hs.settle_audio();
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert!(hs.studio.external_plugin_latencies().is_empty());
    assert!(hs.events().iter().any(|event| matches!(event,
        StudioEvent::Notice { kind: NoticeKind::Warning, text } if text.contains("901"))));
    assert_aligned(&mut hs, 0);
}

#[test]
fn removing_track_then_undoing_does_not_reintroduce_an_unhosted_effect() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-track-undo");
    attach_delay(&mut hs, wet);
    let version = hs.port().live.borrow().stats().plan_version;
    let clip = hs
        .studio
        .project()
        .clips()
        .values()
        .find(|c| c.track == wet)
        .unwrap()
        .id;
    hs.commit(Command::Batch(vec![
        Command::RemoveClip { id: clip },
        Command::RemoveTrack { id: wet },
    ]));
    wait_for_plan_version(&mut hs, version + 1);
    let version = hs.port().live.borrow().stats().plan_version;
    assert!(hs.studio.undo().changed);
    wait_for_plan_version(&mut hs, version + 1);
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert_aligned(&mut hs, 0);
    attach_delay(&mut hs, wet);
    assert_aligned(&mut hs, 64);
}

#[test]
fn driver_reopen_without_a_custom_slot_recipe_refreshes_compensation_while_stopped() {
    use purloom_app::PlaybackState;
    use purloom_engine::DriverEvent;
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-driver-reopen");
    attach_delay(&mut hs, wet);
    let port = hs.port();
    port.out.telemetry().report(DriverEvent::REBUILD);
    hs.poll();
    port.advance(1200 * MS);
    hs.until("driver reopened", |s| {
        s.audio()
            .is_some_and(|status| status.state == PlaybackState::Running)
            && port.live.borrow().stats().counters.rebuilds == 1
    });
    assert!(hs.studio.external_plugin_status(901).is_none());
    assert!(hs.studio.audio().unwrap().compiling);
    hs.settle_audio();
    assert_aligned(&mut hs, 0);
}

#[test]
fn save_as_keeps_live_audio_meter_probes_with_the_plugin() {
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-meter-save-as");
    attach_delay(&mut hs, wet);
    let mut sync = V2SyncState::default();
    let mut vm = StudioViewModel::empty(None);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.0);
    assert_eq!(vm.master_rms_db, [-60.0; 2]);
    hs.studio.save_as(hs.temp.join("copy")).unwrap();
    hs.settle_audio();
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.1);
    assert_aligned(&mut hs, 64);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.2);
    assert!(vm.master_rms_db[0] > -50.0, "{:?}", vm.master_rms_db);
    assert!(vm.master_spectrum_bins.iter().any(|db| *db > -90.0));
}

#[test]
fn wrong_plugin_state_cannot_replace_an_existing_slot() {
    use purloom_engine::{PluginOpaqueState, WorkerPluginSpec};
    let (mut hs, wet, _) = setup_two_track_impulse_studio("live-plugin-wrong-state");
    attach_delay(&mut hs, wet);
    let initial = hs.studio.external_plugin_generation(901);
    hs.studio
        .set_plugin_worker_spec("com.purloom.test.delay", WorkerPluginSpec::Gain(0.5));
    hs.studio.save_external_plugin_state(
        901,
        PluginOpaqueState::new(PluginFormat::Clap, "different.plugin", "1", Vec::new(), 3),
    );
    assert!(matches!(
        hs.studio.recover_external_plugin(901),
        Err(PluginError::StateLoadFailed(_))
    ));
    assert_eq!(hs.studio.external_plugin_generation(901), initial);
    assert_aligned(&mut hs, 64);
}

#[test]
fn driver_reopen_reconnects_the_live_meter_probe() {
    let (mut hs, _, _) = setup_two_track_impulse_studio("live-plugin-probe-reopen");
    let mut sync = V2SyncState::default();
    let mut vm = StudioViewModel::empty(None);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.0);
    assert_eq!(vm.master_rms_db, [-60.0; 2]);
    let port = hs.port();
    port.out
        .telemetry()
        .report(purloom_engine::DriverEvent::REBUILD);
    hs.poll();
    port.advance(1200 * MS);
    hs.settle_audio();
    assert_eq!(port.live.borrow().stats().counters.rebuilds, 1);
    assert_aligned(&mut hs, 0);
    sync_from_studio(&mut hs.studio, &mut vm, &mut sync, 0.2);
    assert!(vm.master_rms_db[0] > -50.0, "{:?}", vm.master_rms_db);
    assert!(vm.master_spectrum_bins.iter().any(|db| *db > -90.0));
}
