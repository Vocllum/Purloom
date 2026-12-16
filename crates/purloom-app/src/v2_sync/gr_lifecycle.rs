use super::*;
use crate::playback::{PlaybackPort, PlaybackState, PlaybackStatus};
use crate::studio::Services;
use purloom_core::{ChangeSet, Command, DeviceId, LoopRange, Project};
use purloom_engine::{
    DspProbeConsumer, DspProbeProducer, DspProbeRing, DEFAULT_DSP_PROBE_CAPACITY,
};

struct ProbePort(Option<DspProbeConsumer>);

impl PlaybackPort for ProbePort {
    fn play_from(&mut self, _: Tick) {}
    fn stop(&mut self) -> Tick {
        Tick(0)
    }
    fn seek(&mut self, _: Tick) {}
    fn set_loop(&mut self, _: Option<LoopRange>) {}
    fn project_changed(&mut self, _: &Project, _: &ChangeSet) {}
    fn poll(&mut self) {}
    fn take_peaks(&mut self) -> [f32; 2] {
        [0.; 2]
    }
    fn take_dsp_probe_consumer(&mut self) -> Option<DspProbeConsumer> {
        self.0.take()
    }
    fn status(&mut self) -> PlaybackStatus {
        PlaybackStatus {
            state: PlaybackState::Running,
            rate: Some(48_000),
            buffer_frames: Some(256),
            muted: false,
            cpu_pct: 0.,
            latency_ms: 0.,
            playing: true,
            position: Tick(0),
            compiling: false,
            deadline_misses: 0,
            late_callbacks: 0,
            max_callback_ns: 0,
            notices: vec![],
            banner: None,
        }
    }
}

struct Rack {
    studio: Studio,
    vm: StudioViewModel,
    sync: V2SyncState,
    track: TrackId,
    tx: DspProbeProducer,
}

impl Rack {
    fn new() -> Self {
        let mut studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("gr-sync-ut"),
            Services::headless(),
        );
        let track = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: "Voice".to_owned(),
                })
                .changes
                .created[0],
        );
        for _ in 0..3 {
            assert!(
                studio
                    .insert_factory_device("purloom.compressor", track, None)
                    .changed
            );
        }
        let (tx, rx) = DspProbeRing::new(DEFAULT_DSP_PROBE_CAPACITY * 3);
        studio.attach_playback(Box::new(ProbePort(Some(rx))));
        let mut rack = Self {
            studio,
            vm: StudioViewModel::empty(None),
            sync: V2SyncState::default(),
            track,
            tx,
        };
        rack.tick();
        assert_eq!(rack.vm.devices.len(), 3);
        rack
    }

    fn tick(&mut self) {
        sync_from_studio(&mut self.studio, &mut self.vm, &mut self.sync, 0.1);
    }

    fn peak(&mut self, slot: u16, db: f32) {
        let source = self.vm.devices[usize::from(slot)].id;
        assert!(self
            .tx
            .push_compressor_gr_for(self.track.0, slot, Some(source), db, -5.));
    }

    fn readings(&self) -> Vec<Option<f32>> {
        self.vm.device_telemetry.iter().map(|t| t.gr_db).collect()
    }
}

#[test]
fn bypass_drops_a_single_peak_and_queued_samples_even_across_reenable() {
    let mut r = Rack::new();
    let id = DeviceId(r.vm.devices[1].id);
    r.peak(0, -4.);
    r.peak(1, -17.);
    r.peak(2, -8.);
    r.tick();
    assert_eq!(r.readings(), [Some(-4.), Some(-17.), Some(-8.)]);
    r.peak(1, -19.);
    assert!(
        r.studio
            .commit(Command::SetDeviceEnabled { id, enabled: false })
            .changed
    );
    r.tick();
    assert_eq!(r.readings(), [Some(-4.), None, Some(-8.)]);
    assert_eq!(r.sync.dsp_probe_state.device_input_db(r.track.0, 1), None);
    assert!(!r.vm.devices[1].subtitle.starts_with("GR "));
    r.peak(1, -20.);
    r.tick();
    r.peak(1, -21.);
    assert!(
        r.studio
            .commit(Command::SetDeviceEnabled { id, enabled: true })
            .changed
    );
    r.tick();
    assert_eq!(r.readings(), [Some(-4.), None, Some(-8.)]);
    r.peak(1, 0.);
    r.tick();
    assert_eq!(r.readings(), [Some(-4.), Some(0.), Some(-8.)]);
}

#[test]
fn swapped_slots_do_not_trade_peaks_or_replay_an_old_fifo_tail() {
    let mut r = Rack::new();
    let id = DeviceId(r.vm.devices[2].id);
    r.peak(0, -4.);
    r.peak(1, -17.);
    r.peak(2, -8.);
    r.tick();
    assert!(
        r.studio
            .commit(Command::MoveDevice {
                id,
                track: r.track,
                position: 1
            })
            .changed
    );
    r.peak(0, -6.);
    r.peak(1, -23.);
    for _ in 0..DEFAULT_DSP_PROBE_CAPACITY * 2 {
        assert!(r.tx.push_modulator(r.track.0, 0, 0.75));
    }
    r.peak(2, -31.);
    r.tick();
    assert_eq!(r.vm.devices[1].id, id.0);
    assert_eq!(r.readings(), [Some(-6.), None, None]);
    assert_eq!(
        r.sync.dsp_probe_state.modulator_value(r.track.0, 0),
        Some(0.75)
    );
    r.peak(1, -2.);
    r.peak(2, -5.);
    r.tick();
    assert_eq!(r.readings(), [Some(-6.), Some(-2.), Some(-5.)]);
}

#[test]
fn removal_at_the_same_position_and_project_reset_retire_the_old_owner() {
    let mut r = Rack::new();
    let id = DeviceId(r.vm.devices[2].id);
    r.peak(0, -3.);
    r.peak(2, -28.);
    r.tick();
    assert!(r.studio.commit(Command::RemoveDevice { id }).changed);
    assert!(
        r.studio
            .insert_factory_device("purloom.compressor", r.track, None)
            .changed
    );
    r.peak(2, -30.);
    r.tick();
    assert_ne!(r.vm.devices[2].id, id.0);
    assert_eq!(r.readings(), [Some(-3.), None, None]);
    r.peak(2, 0.);
    r.tick();
    assert_eq!(r.readings(), [Some(-3.), None, Some(0.)]);
    r.peak(2, -33.);
    r.sync.reset_for_new_project();
    r.tick();
    assert_eq!(r.readings(), [None, None, None]);
    r.peak(2, -1.);
    r.tick();
    assert_eq!(r.readings(), [None, None, Some(-1.)]);
}

#[test]
fn probe_detach_removes_live_subtitle_without_hiding_latency() {
    let mut r = Rack::new();
    let id = r.vm.devices[1].id;
    r.peak(1, -19.);
    r.tick();
    assert!(r.vm.devices[1].subtitle.starts_with("GR -19.0"));
    r.sync.pdc_device_latency_frames.insert(id, 240);
    devices::sync_device_live_telemetry(&r.studio, &mut r.vm, &r.sync, None);
    let sub = &r.vm.devices[1].subtitle;
    assert!(sub.contains("PDC 240"), "{sub}");
    assert!(!sub.starts_with("GR "), "{sub}");
    r.studio.attach_playback(Box::new(ProbePort(None)));
    r.tick();
    assert_eq!(r.readings(), [None, None, None]);
    assert!(!r.vm.devices[1].subtitle.starts_with("GR "));
}

#[test]
fn unbound_or_foreign_packets_do_not_claim_a_live_meter() {
    let mut r = Rack::new();
    let other = r.vm.devices[1].id;
    assert!(r.tx.push_compressor_gr(r.track.0, 0, -15., -5.));
    assert!(r
        .tx
        .push_compressor_gr_for(r.track.0, 0, Some(other), -22., -5.));
    r.tick();
    assert_eq!(r.readings(), [None, None, None]);
    r.peak(0, -3.);
    r.tick();
    assert_eq!(r.readings(), [Some(-3.), None, None]);
}

#[test]
fn a_foreign_card_or_nonfinite_packet_cannot_claim_a_live_meter() {
    let mut r = Rack::new();
    r.peak(0, -7.);
    r.peak(1, f32::NAN);
    r.tick();
    assert_eq!(r.readings(), [Some(-7.), None, None]);
    r.vm.devices.swap(0, 1);
    devices::sync_device_live_telemetry(
        &r.studio,
        &mut r.vm,
        &r.sync,
        Some(&r.sync.dsp_probe_state),
    );
    let overlay = devices::collect_device_live_telemetry(
        &r.vm,
        &r.studio,
        &r.sync,
        Some(&r.sync.dsp_probe_state),
    );
    assert!(overlay.iter().all(|entry| entry.gr_db.is_none()));
    assert!(r.vm.devices.iter().all(|d| !d.subtitle.starts_with("GR ")));
}

#[test]
fn new_stream_reuses_neither_the_previous_peak_nor_its_fifo_boundary() {
    let mut r = Rack::new();
    r.peak(0, -25.);
    r.tick();
    let (mut next, rx) = DspProbeRing::new(8);
    assert!(next.push_compressor_gr_for(r.track.0, 0, Some(r.vm.devices[0].id), -1., -8.));
    r.studio.attach_playback(Box::new(ProbePort(Some(rx))));
    r.tick();
    assert_eq!(r.readings(), [Some(-1.), None, None]);
}

#[test]
fn late_packets_from_previous_bus_do_not_cross_wired_compressors() {
    use purloom_audio_io::{encode_wav, AssetStore, Dither, OutputFormat};
    use purloom_core::{hash_file, AssetId};
    use purloom_engine::{
        compile_live, compile_track, host_pair, Budget, DeviceFormat, EngineConfig, ManualClock,
        ModuleRegistry, PumpConfig,
    };
    use std::sync::Arc;

    const RATE: u32 = 48_000;
    let mut r = Rack::new();
    let voice = r.track;
    let dir = super::tests::TestDir::new("dual-compressor");
    let wav = dir.0.join("tone.wav");
    std::fs::write(
        &wav,
        encode_wav(&[0.5; 8192], 2, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let asset = AssetId(r.studio.project().next_id());
    assert!(
        r.studio
            .commit(Command::AddAsset {
                rel_path: "tone.wav".into(),
                content_hash: hash_file(&wav).unwrap(),
                channels: 2,
                sample_rate: RATE,
                frames: 4096,
            })
            .changed
    );
    assert!(
        r.studio
            .commit(Command::AddClip {
                track: voice,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: 4096,
            })
            .changed
    );
    let ids: Vec<_> = r.vm.devices.iter().map(|d| DeviceId(d.id)).collect();
    for (id, threshold, ratio) in [(ids[0], 0.5, 0.0), (ids[1], 0.5, 1.0), (ids[2], 0.2, 1.0)] {
        for (key, value) in [
            ("threshold_db", threshold),
            ("ratio", ratio),
            ("attack_ms", 0.0),
            ("release_ms", 0.0),
            ("knee_db", 0.0),
        ] {
            r.studio.commit(Command::SetDeviceParam {
                id,
                key: ParamKey::new(key).unwrap(),
                value,
            });
        }
    }
    let registry = ModuleRegistry::builtin();
    let mut store = AssetStore::new(dir.0.clone(), 1 << 24);
    let prepared = compile_live(r.studio.project(), &mut store, &registry, RATE).unwrap();
    assert!(
        prepared.diagnostics.is_empty(),
        "{:?}",
        prepared.diagnostics
    );
    let (mut ctl, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig::new(DeviceFormat::F32, 2),
        prepared.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut rx = ctl.take_dsp_probe_consumer().unwrap();
    ctl.play().unwrap();
    pump.render(&mut [0.0_f32; 6144]);
    rx.drain_all(|_| {});
    r.studio.attach_playback(Box::new(ProbePort(Some(rx))));
    r.tick();
    let values = |r: &Rack| {
        r.readings()
            .into_iter()
            .map(|v| v.map(|d| (d * 100.).round() as i32))
            .collect::<Vec<_>>()
    };
    let mut pcm = [0.0_f32; 514];
    pump.render(&mut pcm);
    assert!(pcm.iter().any(|&s| s != 0.0));
    r.tick();
    assert_eq!(values(&r), [Some(0), Some(-2278), Some(-1824)]);
    let gain_sum = |r: &Rack| r.readings().into_iter().map(Option::unwrap).sum::<f32>();
    let original = (pcm[512], gain_sum(&r));

    assert!(
        r.studio
            .commit(Command::MoveDevice {
                id: ids[2],
                track: voice,
                position: 1,
            })
            .changed
    );
    r.tick();
    assert_eq!(r.vm.devices[1].id, ids[2].0);
    assert_eq!(values(&r), [Some(0), None, None]);
    // The FIFO was empty at the move; the audio thread still runs the previous bus.
    pump.render(&mut pcm);
    r.tick();
    assert_eq!(values(&r), [Some(0), None, None]);
    let fresh = compile_track(
        r.studio.project(),
        &store,
        &registry,
        RATE,
        voice,
        &mut Budget::new(),
    )
    .unwrap();
    assert!(fresh.diagnostics.is_empty());
    ctl.swap_bus(RATE, fresh.bus).unwrap();
    pump.render(&mut pcm);
    r.tick();
    let new = values(&r);
    assert_eq!(&new[..2], &[Some(0), Some(-3988)]);
    // The moved instance keeps its 5 ms release; validate the live pair against audio.
    assert!((-2278..0).contains(&new[2].unwrap()));
    let measured_change = 20. * (pcm[512] / original.0).abs().log10();
    assert!((measured_change - (gain_sum(&r) - original.1)).abs() < 0.002);
    assert_eq!(r.sync.dsp_probe_state.dropped_packets, 0);
    assert_eq!(ctl.poll().collected, 1);
}
