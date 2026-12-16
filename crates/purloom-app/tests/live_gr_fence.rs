mod playback_sim;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use playback_sim::{sim, Scene, MS};
use purloom_app::legacy_domain::timeline::{GridMode, Viewport};
use purloom_app::studio::{Services, Studio};
use purloom_app::v2_sync::{sync_from_studio, V2SyncState};
use purloom_app::{AppAction, LiveConfig, LivePlayback, PlaybackState, ViewContext};
use purloom_core::{Command, DeviceId, ModuleKind, ParamKey, SuiteRef, TrackId};
use purloom_devices::ModuleRegistry;
use purloom_engine::{plan_expand, ManualClock};
use purloom_features::StudioViewModel;

const RATE: u32 = 48_000;
const KIND: &str = "purloom.compressor";

struct Rig {
    audio: sim::Sim,
    clock: Arc<ManualClock>,
    studio: Studio,
    vm: StudioViewModel,
    sync: V2SyncState,
    wall: f64,
    id: DeviceId,
    neighbor: DeviceId,
    track: TrackId,
    _scene: Scene,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let mut scene = Scene::new(tag);
        let (track, _) = scene.audible("source", RATE);
        let id = DeviceId(scene.project.next_id());
        scene.run(Command::AddDevice {
            track,
            position: 0,
            kind: ModuleKind::new(KIND).unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::from([
                (ParamKey::new("threshold_db").unwrap(), 0.2),
                (ParamKey::new("ratio").unwrap(), 1.0),
                (ParamKey::new("attack_ms").unwrap(), 0.0),
                (ParamKey::new("release_ms").unwrap(), 0.0),
            ]),
        });
        let neighbor = DeviceId(scene.project.next_id());
        scene.run(Command::AddDevice {
            track,
            position: 1,
            kind: ModuleKind::new(KIND).unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::from([(ParamKey::new("ratio").unwrap(), 0.)]),
        });
        let mut studio = Studio::from_project(
            scene.project.snapshot(),
            BTreeMap::new(),
            scene.dir.clone(),
            Services::headless(),
        );
        let clock = Arc::new(ManualClock::new(0));
        let audio = sim::Sim::new(Arc::clone(&clock), sim::Log::default(), RATE);
        let backend = audio.clone();
        let cfg = LiveConfig::new(
            Box::new(move || Ok(backend.backend())),
            clock.clone(),
            scene.dir.clone(),
        );
        studio.attach_playback(Box::new(LivePlayback::start(cfg, studio.project())));
        let mut r = Self {
            audio,
            clock,
            studio,
            vm: StudioViewModel::empty(None),
            sync: V2SyncState::default(),
            wall: 0.,
            id,
            neighbor,
            track,
            _scene: scene,
        };
        r.vm.selected_track_id = track.0;
        r.wait_queued();
        let applied = r.studio.perform(
            AppAction::PlayStop,
            ViewContext {
                viewport: Viewport {
                    left: 0.,
                    scale: 1.,
                },
                width_px: 960.,
                grid: GridMode::DEFAULT,
                mac: false,
            },
        );
        assert!(applied.message.is_none(), "{applied:?}");
        r.render();
        r.poll();
        r.wait_queued();
        r.read();
        r.render();
        assert!(r.read().is_some_and(|gr| gr < -3.));
        r
    }

    fn run(&mut self, command: Command) {
        let applied = self.studio.commit(command);
        assert!(applied.changed && applied.message.is_none(), "{applied:?}");
    }

    fn poll(&mut self) {
        self.clock.advance(60 * MS);
        self.wall += 0.06;
        self.studio.poll(self.wall);
    }

    fn wait_queued(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(8);
        self.clock.advance(60 * MS);
        loop {
            self.wall += 0.06;
            self.studio.poll(self.wall);
            if self
                .studio
                .audio()
                .is_some_and(|s| s.state == PlaybackState::Running && !s.compiling)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "graph was not queued {:?}",
                self.studio.audio()
            );
            std::thread::yield_now();
        }
    }

    fn render(&self) {
        self.audio
            .render(256)
            .expect("running deterministic backend");
    }

    fn read(&mut self) -> Option<f32> {
        sync_from_studio(&mut self.studio, &mut self.vm, &mut self.sync, self.wall);
        assert_eq!(self.vm.selected_track_id, self.track.0);
        self.vm
            .device_telemetry
            .iter()
            .find(|v| v.device_id == self.id.0)?
            .gr_db
    }

    fn assert_neighbor(&self) {
        assert_eq!(
            self.vm
                .device_telemetry
                .iter()
                .find(|t| t.device_id == self.neighbor.0)
                .and_then(|t| t.gr_db),
            Some(0.),
            "unchanged compressor in the same rack"
        );
    }

    fn assert_no_old(&mut self) {
        assert_eq!(self.read(), None, "initial queue boundary");
        self.assert_neighbor();
        self.render();
        assert_eq!(
            self.read(),
            None,
            "an old callback after the empty FIFO boundary"
        );
        self.assert_neighbor();
        self.wait_queued();
        assert_eq!(
            self.read(),
            None,
            "compile/queue completion is not callback confirmation"
        );
        self.render();
        assert_eq!(
            self.read(),
            None,
            "without collection the applied boundary is not known"
        );
        self.poll();
        assert_eq!(
            self.read(),
            None,
            "the first confirmation must drain the old FIFO prefix"
        );
        self.await_fresh_zero();
    }

    fn await_fresh_zero(&mut self) {
        assert_eq!(self.await_fresh(), 0., "received a stale gain peak");
    }

    fn await_fresh(&mut self) -> f32 {
        for _ in 0..8 {
            if self.studio.audio().is_some_and(|s| s.compiling) {
                // A new plan can be requested while settling a previous swap.
                // Do not exhaust simulated callbacks before its compiler gets CPU time.
                self.wait_queued();
            }
            self.render();
            self.poll();
            if let Some(gr) = self.read() {
                return gr;
            }
        }
        panic!("no reading from confirmed graph: {:?}", self.studio.audio());
    }
}

#[test]
fn replacement_keeps_mixed_same_card_gr_hidden_until_callback_confirmation() {
    let mut r = Rig::new("replace-gr-leaf");
    let mut cmd = plan_expand(r.studio.project(), r.id, &ModuleRegistry::builtin()).unwrap();
    let Command::ReplaceInstance {
        inner: Some(suite), ..
    } = &mut cmd
    else {
        panic!("expected expansion");
    };
    suite.origin = Some(SuiteRef {
        kind: ModuleKind::new(KIND).unwrap(),
        version: 1,
    });
    assert_ne!(suite.nodes[0].id, r.id);
    suite.nodes[0]
        .params
        .insert(ParamKey::new("ratio").unwrap(), 0.);
    r.run(cmd);
    r.assert_no_old();
}

#[test]
fn bypass_and_reenable_cannot_accept_a_late_same_card_gr_from_before_bypass() {
    let mut r = Rig::new("late-gr-after-bypass");
    r.run(Command::SetDeviceEnabled {
        id: r.id,
        enabled: false,
    });
    assert_eq!(r.read(), None);
    r.run(Command::SetDeviceParam {
        id: r.id,
        key: ParamKey::new("ratio").unwrap(),
        value: 0.,
    });
    r.run(Command::SetDeviceEnabled {
        id: r.id,
        enabled: true,
    });
    r.assert_no_old();
}

#[test]
fn same_slot_bypass_cycle_between_ui_ticks_clears_the_confirmed_fifo_prefix() {
    let mut r = Rig::new("hidden-bypass-gr");
    r.run(Command::SetDeviceEnabled {
        id: r.id,
        enabled: false,
    });
    r.run(Command::SetDeviceParam {
        id: r.id,
        key: ParamKey::new("ratio").unwrap(),
        value: 0.,
    });
    r.run(Command::SetDeviceEnabled {
        id: r.id,
        enabled: true,
    });
    r.render();
    r.wait_queued();
    for _ in 0..4 {
        r.render();
        r.poll();
    }
    assert_eq!(
        r.read(),
        None,
        "the UI did not observe the pending transition"
    );
    r.await_fresh_zero();
}

#[test]
fn unrelated_whole_plan_rebuild_does_not_drop_current_gr() {
    let mut r = Rig::new("unrelated-graph-gr");
    r.run(Command::AddTrack {
        name: "Empty".into(),
    });
    assert!(r.read().is_some_and(|gr| gr < -3.));
    r.render();
    assert!(r.read().is_some_and(|gr| gr < -3.));
    r.wait_queued();
    r.render();
    r.poll();
    assert!(r.read().is_some_and(|gr| gr < -3.));

    for value in [0.25, 0.30, 0.32, 0.35] {
        r.run(Command::SetDeviceParam {
            id: r.id,
            key: ParamKey::new("threshold_db").unwrap(),
            value,
        });
        r.render();
        r.poll();
        assert!(
            r.read().is_some(),
            "an ordinary live knob edit should keep the meter"
        );
    }
    r.run(Command::SetDeviceParam {
        id: r.neighbor,
        key: ParamKey::new("threshold_db").unwrap(),
        value: 0.15,
    });
    r.run(Command::AddTrack {
        name: "Another empty track".into(),
    });
    assert!(
        r.read().is_some(),
        "a batch of unpublished native control values does not change the rack"
    );
    r.assert_neighbor();
    r.wait_queued();
    r.render();
    r.poll();
    assert!(r.read().is_some());
    r.assert_neighbor();
}

#[test]
fn a_new_playback_session_does_not_keep_the_old_consumer_with_an_equal_rebuild_count() {
    let mut r = Rig::new("gr-recovery-session");
    r.render();
    r.audio
        .fail_probe(Some(purloom_app::BackendError::Permission));
    r.audio.emit(purloom_app::BackendEvent::Lost);
    for _ in 0..24 {
        r.poll();
        if r.studio
            .audio()
            .is_some_and(|status| status.state == PlaybackState::Failed)
        {
            break;
        }
    }
    assert!(r
        .studio
        .audio()
        .is_some_and(|status| status.state == PlaybackState::Failed));
    r.audio.fail_probe(None);
    r.clock.advance(1_100 * MS);
    r.run(Command::AddTrack {
        name: "Restart output".into(),
    });
    r.wait_queued();
    assert_eq!(r.audio.opens().len(), 2);
    assert_eq!(
        r.read(),
        None,
        "a new session has no packets from its predecessor"
    );
    r.render();
    r.poll();
    assert!(
        r.read().is_some(),
        "restored session exposes its own probe consumer"
    );
}

#[test]
fn same_leaf_replacement_is_not_a_live_knob_update() {
    let mut r = Rig::new("gr-same-leaf");
    let mut params = r.studio.project().device(r.id).unwrap().params.clone();
    params.insert(ParamKey::new("ratio").unwrap(), 0.);
    r.run(Command::ReplaceInstance {
        id: r.id,
        kind: ModuleKind::new(KIND).unwrap(),
        module_version: 1,
        params,
        inner: None,
    });
    r.assert_no_old();
}

#[test]
fn same_leaf_replacement_can_restore_published_values_after_an_unpublished_edit() {
    let mut r = Rig::new("gr-same-leaf-pending");
    let params = r.studio.project().device(r.id).unwrap().params.clone();
    r.run(Command::SetDeviceParam {
        id: r.id,
        key: ParamKey::new("threshold_db").unwrap(),
        value: 0.45,
    });
    r.render();
    r.poll();
    assert!(r.read().is_some(), "live knob must not clear a meter");
    r.run(Command::ReplaceInstance {
        id: r.id,
        kind: ModuleKind::new(KIND).unwrap(),
        module_version: 1,
        params,
        inner: None,
    });
    assert_eq!(
        r.read(),
        None,
        "reset to previous snapshot is not a live update"
    );
    r.assert_neighbor();
    r.render();
    assert_eq!(r.read(), None, "the old callback must remain hidden");
    r.wait_queued();
    r.render();
    r.poll();
    assert_eq!(r.read(), None);
    let fresh = r.await_fresh();
    assert!(fresh < -3., "original ratio not restored: {fresh}");
}
