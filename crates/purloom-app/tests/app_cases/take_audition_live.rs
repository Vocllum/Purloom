use crate::lifecycle_support::Temp;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use purloom_app::studio::{Services, Studio};
use purloom_app::{PlaybackPort, PlaybackState, PlaybackStatus};
use purloom_audio_io::{AssetStore, Pcm, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    AssetId, ChangeSet, ClipId, Command, History, LaneId, LoopRange, Project, Tick, TrackId,
};
use purloom_engine::{compile_live, Engine, EngineConfig, ModuleRegistry, Severity};

const RATE: u32 = 48000;
const FRAMES: usize = 24000;
const HASHES: [&str; 4] = [
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
];
const AMPS: [f32; 4] = [0.125, -0.25, 0.5, 0.75];
#[derive(Default)]
struct AudioProbe {
    latest: Option<Project>,
    changes: Vec<ChangeSet>,
    _home: Option<Temp>,
}
struct CompilePort(Rc<RefCell<AudioProbe>>);
impl PlaybackPort for CompilePort {
    fn play_from(&mut self, _: Tick) {}
    fn stop(&mut self) -> Tick {
        Tick(0)
    }
    fn seek(&mut self, _: Tick) {}
    fn set_loop(&mut self, _: Option<LoopRange>) {}
    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        let mut p = self.0.borrow_mut();
        p.latest = Some(project.snapshot());
        p.changes.push(changes.clone());
    }
    fn poll(&mut self) {}
    fn status(&mut self) -> PlaybackStatus {
        PlaybackStatus {
            state: PlaybackState::Running,
            rate: Some(RATE),
            buffer_frames: Some(256),
            muted: false,
            cpu_pct: 0.,
            latency_ms: 0.,
            playing: false,
            position: Tick(0),
            compiling: false,
            deadline_misses: 0,
            late_callbacks: 0,
            max_callback_ns: 0,
            notices: vec![],
            banner: None,
        }
    }
    fn take_peaks(&mut self) -> [f32; 2] {
        [0., 0.]
    }
}
fn proc_out(project: &Project, at: i64) -> [f32; 512] {
    let mut assets = AssetStore::new(PathBuf::from("."), DEFAULT_BUDGET_BYTES);
    for (i, hash) in HASHES.iter().enumerate() {
        assets.insert_synthetic(
            hash,
            RATE,
            Pcm::new(1, vec![AMPS[i]; FRAMES].into_boxed_slice()).unwrap(),
        );
    }
    let built = compile_live(project, &mut assets, &ModuleRegistry::builtin(), RATE).unwrap();
    assert!(
        !built
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error),
        "{:?}",
        built.diagnostics
    );
    let (mut e, mut p) = Engine::new(EngineConfig::new(RATE), built.plan).unwrap();
    e.seek(at).unwrap();
    e.play().unwrap();
    let mut out = [0.; 512];
    for _ in 0..8 {
        p.process(&mut out);
    }
    out
}
fn latest(probe: &Rc<RefCell<AudioProbe>>, at: i64) -> [f32; 512] {
    proc_out(probe.borrow().latest.as_ref().expect("published plan"), at)
}
fn mean(x: [f32; 512]) -> f32 {
    x.iter().sum::<f32>() / 512.
}
fn add(p: &mut Project, h: &mut History, c: Command) -> u64 {
    h.do_changes(p, c).expect("fixture").created[0]
}
fn run(p: &mut Project, h: &mut History, c: Command) {
    h.do_(p, c).expect("fixture");
}
fn track(p: &mut Project, h: &mut History, name: &str) -> TrackId {
    TrackId(add(
        p,
        h,
        Command::AddTrack {
            name: name.to_owned(),
        },
    ))
}
fn clip(p: &mut Project, h: &mut History, t: TrackId, i: usize, at: Tick) -> ClipId {
    let asset = AssetId(add(
        p,
        h,
        Command::AddAsset {
            rel_path: format!("audio/virtual-{i}.wav"),
            content_hash: HASHES[i].to_owned(),
            channels: 1,
            sample_rate: RATE,
            frames: FRAMES as i64,
        },
    ));
    ClipId(add(
        p,
        h,
        Command::AddClip {
            track: t,
            asset,
            start: at,
            source_offset: 0,
            source_frames: FRAMES as i64,
        },
    ))
}
fn lane(
    p: &mut Project,
    h: &mut History,
    t: TrackId,
    name: &str,
    source: Option<ClipId>,
    ranges: Vec<(Tick, Tick, ClipId)>,
) -> LaneId {
    let id = LaneId(add(
        p,
        h,
        Command::AddTakeLane {
            track: t,
            name: name.to_owned(),
        },
    ));
    if source.is_some() {
        run(
            p,
            h,
            Command::SetTakeLaneSourceClip {
                id,
                source_clip: source,
            },
        );
    }
    if !ranges.is_empty() {
        run(
            p,
            h,
            Command::SetCompRegion {
                take_lane: id,
                active_ranges: ranges,
            },
        );
    }
    id
}
struct Case {
    s: Studio,
    probe: Rc<RefCell<AudioProbe>>,
    track: TrackId,
    a: ClipId,
    b: ClipId,
    la: LaneId,
    lb: LaneId,
}
enum Fixture {
    Modern,
    Legacy,
    LegacyMultiple,
    Reassigned,
    CoveredMultiple,
    Augmenting,
}
fn case(shape: Fixture) -> Case {
    let mut p = Project::new();
    let mut h = History::new();
    let t = track(&mut p, &mut h, "Vocal");
    let a = clip(&mut p, &mut h, t, 0, Tick(0));
    let b = clip(&mut p, &mut h, t, 1, Tick(0));
    let mut ranges = vec![(Tick(0), Tick(960), a)];
    if matches!(shape, Fixture::Legacy) {
        ranges = vec![(Tick(0), Tick(480), a), (Tick(480), Tick(960), a)];
    }
    if matches!(shape, Fixture::Reassigned) {
        let replacement = clip(&mut p, &mut h, t, 2, Tick(0));
        ranges[0].2 = replacement;
        clip(&mut p, &mut h, t, 3, Tick(960));
    }
    let extra = if matches!(
        shape,
        Fixture::LegacyMultiple | Fixture::CoveredMultiple | Fixture::Augmenting
    ) {
        let extra = clip(&mut p, &mut h, t, 2, Tick(960));
        if matches!(shape, Fixture::Augmenting) {
            ranges[0].1 = Tick(480);
        }
        ranges.push((Tick(960), Tick(1920), extra));
        Some(extra)
    } else {
        None
    };
    let la = lane(
        &mut p,
        &mut h,
        t,
        "Comp A",
        matches!(shape, Fixture::Modern | Fixture::Reassigned).then_some(a),
        ranges,
    );
    let lb = lane(&mut p, &mut h, t, "Take B", Some(b), vec![]);
    if matches!(shape, Fixture::CoveredMultiple) {
        lane(&mut p, &mut h, t, "Existing marker", extra, vec![]);
    }
    if matches!(shape, Fixture::Augmenting) {
        lane(
            &mut p,
            &mut h,
            t,
            "Comp A alternate",
            None,
            vec![(Tick(480), Tick(960), a)],
        );
    }
    let home = Temp::new("take-audition-memory");
    let mut s = Studio::from_project(
        p,
        BTreeMap::new(),
        home.path().to_owned(),
        Services::headless(),
    );
    let probe = Rc::new(RefCell::new(AudioProbe {
        _home: Some(home),
        ..AudioProbe::default()
    }));
    s.attach_playback(Box::new(CompilePort(probe.clone())));
    Case {
        s,
        probe,
        track: t,
        a,
        b,
        la,
        lb,
    }
}
#[test]
fn audio_goes_a_b_a_not_just_ui() {
    let Case {
        mut s,
        probe,
        track,
        a,
        b,
        la,
        lb,
    } = case(Fixture::Modern);
    let before = latest(&probe, 1200);
    assert!(mean(before) > 0.03);
    let ranges = s.project().take_lanes().clone();
    let (rev, edits, undo, redo, dirty) = (
        s.revision(),
        s.edits(),
        s.history().undo_len(),
        s.history().redo_len(),
        s.is_dirty(),
    );
    assert_eq!(s.active_comp_segments(track)[0].clip_id, a);
    s.set_audition_take_lane(track, Some(1));
    assert_eq!(s.audition_take_lane(track), Some(1));
    assert_eq!(s.effective_comp_segments(track)[0].clip_id, b);
    assert_eq!(s.project().take_lanes(), &ranges);
    assert_eq!(
        (
            s.revision(),
            s.edits(),
            s.history().undo_len(),
            s.history().redo_len(),
            s.is_dirty()
        ),
        (rev, edits, undo, redo, dirty)
    );
    let live = latest(&probe, 1200);
    assert!(probe
        .borrow()
        .changes
        .last()
        .unwrap()
        .tracks
        .contains(&track));
    assert!(
        mean(live) < -0.03,
        "AUDITION56_PCM_RED UI chose {b:?}; callback only heard {:+.6}, expected negative take",
        mean(live)
    );
    assert_eq!(
        probe.borrow().latest.as_ref().unwrap().take_lanes()[&lb].active_ranges[0].2,
        b
    );
    assert!(probe.borrow().latest.as_ref().unwrap().take_lanes()[&la]
        .active_ranges
        .is_empty());
    s.set_audition_take_lane(track, None);
    assert_eq!(s.audition_take_lane(track), None);
    assert_eq!(
        latest(&probe, 1200).map(f32::to_bits),
        before.map(f32::to_bits)
    );
    assert_eq!(s.project().take_lanes(), &ranges);
}

#[test]
fn auditioning_the_recorded_source_does_not_leak_a_different_comp_choice() {
    let Case {
        mut s,
        probe,
        track,
        a,
        ..
    } = case(Fixture::Reassigned);
    let before = purloom_core::save_to_string(s.project());
    let expected_a = latest(&case(Fixture::Modern).probe, 1200).map(f32::to_bits);
    let comp = latest(&probe, 1200).map(f32::to_bits);
    let unrelated = latest(&probe, 25000).map(f32::to_bits);
    assert_ne!(expected_a, comp);
    assert!(unrelated.iter().any(|&x| x != 0));
    s.set_audition_take_lane(track, Some(0));
    assert_eq!(
        s.audition_take_lane(track),
        Some(0),
        "explicit audio source must remain selectable"
    );
    assert_eq!(s.effective_comp_segments(track)[0].clip_id, a);
    assert_eq!(latest(&probe, 1200).map(f32::to_bits), expected_a);
    assert_eq!(latest(&probe, 25000).map(f32::to_bits), unrelated);
    s.set_audition_take_lane(track, None);
    assert_eq!(latest(&probe, 1200).map(f32::to_bits), comp);
    assert_eq!(purloom_core::save_to_string(s.project()), before);
}
#[test]
fn compatible_legacy_windows_do_not_reappear_as_arranged_audio() {
    for shape in [Fixture::Legacy, Fixture::CoveredMultiple] {
        let Case {
            mut s,
            probe,
            track,
            a,
            la,
            lb,
            ..
        } = case(shape);
        let before = latest(&probe, 1200).map(f32::to_bits);
        let tail = latest(&probe, 25000).map(f32::to_bits);
        let stored = s.project().take_lanes().clone();
        assert_eq!(stored[&la].source_clip, None);
        s.set_audition_take_lane(track, Some(1));
        assert_eq!(s.audition_take_lane(track), Some(1));
        let aud = probe.borrow();
        let model = aud.latest.as_ref().unwrap();
        assert_eq!(model.take_lanes()[&la].source_clip, Some(a));
        assert!(!model.take_lanes()[&lb].active_ranges.is_empty());
        drop(aud);
        assert!(mean(latest(&probe, 1200)) < -0.1);
        assert!(latest(&probe, 25000).iter().all(|x| *x == 0.));
        assert_eq!(s.project().take_lanes(), &stored);
        s.set_audition_take_lane(track, None);
        assert_eq!(latest(&probe, 1200).map(f32::to_bits), before);
        assert_eq!(latest(&probe, 25000).map(f32::to_bits), tail);
    }
}
#[test]
fn ambiguous_legacy_multiple_sources_refuse_without_losing_a_clip() {
    let Case {
        mut s,
        probe,
        track,
        ..
    } = case(Fixture::LegacyMultiple);
    let before = latest(&probe, 1200).map(f32::to_bits);
    let tail = latest(&probe, 25000).map(f32::to_bits);
    let observed = probe.borrow().changes.len();
    let ranges = s.project().take_lanes().clone();
    s.set_audition_take_lane(track, Some(1));
    assert_eq!(s.audition_take_lane(track), None);
    assert_eq!(probe.borrow().changes.len(), observed);
    assert_eq!(latest(&probe, 1200).map(f32::to_bits), before);
    assert_eq!(latest(&probe, 25000).map(f32::to_bits), tail);
    assert_eq!(s.project().take_lanes(), &ranges);
}
#[test]
fn ordinary_edits_undo_redo_and_reattach_keep_the_same_audition_id() {
    let Case {
        mut s,
        probe,
        track,
        a,
        b,
        la,
        lb,
    } = case(Fixture::Modern);
    s.set_audition_take_lane(track, Some(1));
    assert!(mean(latest(&probe, 1200)) < -0.1);
    assert!(s.set_comp_region(la, vec![(Tick(0), Tick(480), a)]).changed);
    assert!(mean(latest(&probe, 1200)) < -0.1);
    assert!(s.undo().changed);
    assert!(mean(latest(&probe, 1200)) < -0.1);
    assert!(s.redo().changed);
    assert!(mean(latest(&probe, 1200)) < -0.1);
    assert!(s.remove_take_lane(la).changed);
    assert_eq!(s.audition_take_lane(track), Some(0));
    assert_eq!(s.effective_comp_segments(track)[0].clip_id, b);
    assert!(s.undo().changed);
    assert_eq!(s.audition_take_lane(track), Some(1));
    let second = Rc::new(RefCell::new(AudioProbe::default()));
    s.attach_playback(Box::new(CompilePort(second.clone())));
    assert!(mean(latest(&second, 1200)) < -0.1);
    assert!(
        s.commit(Command::Batch(vec![
            Command::RemoveTakeLane { id: lb },
            Command::RemoveClip { id: b }
        ]))
        .changed
    );
    assert_eq!(s.audition_take_lane(track), None);
    assert!(mean(latest(&second, 1200)) > 0.03);
    assert!(s.undo().changed);
    assert_eq!(s.audition_take_lane(track), None);
    assert!(mean(latest(&second, 1200)) > 0.03);
}
#[test]
fn midi_windows_are_not_selected_or_rewritten() {
    let Case {
        mut s,
        probe,
        track,
        ..
    } = case(Fixture::Modern);
    let note = ClipId(
        s.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        })
        .changes
        .created[0],
    );
    let ml = LaneId(
        s.commit(Command::AddTakeLane {
            track,
            name: "Midi".to_owned(),
        })
        .changes
        .created[0],
    );
    assert!(
        s.commit(Command::SetTakeLaneSourceClip {
            id: ml,
            source_clip: Some(note)
        })
        .changed
    );
    assert!(
        s.set_comp_region(ml, vec![(Tick(0), Tick(960), note)])
            .changed
    );
    let model = s.project().take_lanes()[&ml].clone();
    let count = probe.borrow().changes.len();
    s.set_audition_take_lane(track, Some(2));
    assert_eq!(s.audition_take_lane(track), None);
    assert_eq!(probe.borrow().changes.len(), count);
    s.set_audition_take_lane(track, Some(1));
    assert_eq!(s.audition_take_lane(track), Some(1));
    assert_eq!(
        probe.borrow().latest.as_ref().unwrap().take_lanes()[&ml],
        model
    );
    assert_eq!(s.project().take_lanes()[&ml], model);
}
#[test]
fn a_new_document_with_the_same_ids_does_not_inherit_another_documents_solo() {
    let Case { mut s, track, .. } = case(Fixture::Modern);
    s.set_audition_take_lane(track, Some(1));
    let Case {
        s: new,
        probe,
        track: other,
        ..
    } = case(Fixture::Modern);
    assert_eq!(track, other);
    assert_eq!(new.audition_take_lane(other), None);
    assert!(mean(latest(&probe, 1200)) > 0.03);
}

#[test]
fn legacy_markers_can_reassign_a_previous_choice_to_preserve_all_clips() {
    let Case {
        mut s,
        probe,
        track,
        a,
        la,
        ..
    } = case(Fixture::Augmenting);
    let stored = s.project().take_lanes().clone();
    let extra = stored[&la].active_ranges[1].2;
    let alternate = s.take_lanes(track)[2].id;
    let tail = latest(&probe, 25000).map(f32::to_bits);
    s.set_audition_take_lane(track, Some(1));
    assert_eq!(s.audition_take_lane(track), Some(1));
    let aud = probe.borrow();
    let model = aud.latest.as_ref().unwrap();
    assert_eq!(model.take_lanes()[&la].source_clip, Some(extra));
    assert_eq!(model.take_lanes()[&alternate].source_clip, Some(a));
    drop(aud);
    assert!(mean(latest(&probe, 1200)) < -0.1);
    assert!(latest(&probe, 25000).iter().all(|x| *x == 0.));
    assert_eq!(s.project().take_lanes(), &stored);
    s.set_audition_take_lane(track, None);
    assert_eq!(latest(&probe, 25000).map(f32::to_bits), tail);
}

mod document_and_view {
    use super::*;
    use crate::sim;
    use std::fs;
    use std::io::BufReader;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use purloom_app::studio::{FreezeOptions, Request, StudioEvent};
    use purloom_app::{ExportRequest, LiveConfig, LivePlayback, V2HeadlessApp};
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat, WavReader};
    use purloom_engine::{ExportRange, ExportRate, ManualClock};
    use purloom_features::{comping::ID_COMP_TAKE_SOLO_BASE, V2Action, ViewMode};
    use purloom_gfx::Point;
    use purloom_ui_core::{InputEvent, Modifiers, PointerButton};

    #[derive(Clone)]
    struct Device {
        folder: PathBuf,
        clock: Arc<ManualClock>,
        sim: sim::Sim,
    }
    type Devices = Rc<RefCell<Vec<Device>>>;

    fn services(devices: &Devices) -> Services {
        let devices = devices.clone();
        let mut s = Services::headless();
        s.playback = Some(Box::new(move |folder, project| {
            let clock = Arc::new(ManualClock::new(0));
            let sim = sim::Sim::new(clock.clone(), Default::default(), RATE);
            let handle = sim.clone();
            let start = LiveConfig::new(
                Box::new(move || Ok(handle.backend())),
                clock.clone(),
                folder.to_owned(),
            );
            devices.borrow_mut().push(Device {
                folder: folder.to_owned(),
                clock,
                sim,
            });
            Box::new(LivePlayback::start(start, project))
        }));
        s
    }

    fn song(folder: &Path, a: f32, b: f32) -> (TrackId, LaneId) {
        let mut p = Project::new();
        let mut h = History::new();
        let t = track(&mut p, &mut h, "Take Source");
        let mut ids = vec![];
        for (i, amp) in [(0, a), (1, b)] {
            let path = folder.join(format!("test-input-{i}.wav"));
            fs::write(
                &path,
                encode_wav(
                    &vec![amp; FRAMES],
                    1,
                    RATE,
                    OutputFormat::Float32,
                    Dither::None,
                )
                .unwrap(),
            )
            .unwrap();
            let imported = import_wav_into(folder, &path, &p).unwrap();
            let asset = AssetId(add(&mut p, &mut h, imported.add_asset()));
            ids.push(ClipId(add(
                &mut p,
                &mut h,
                Command::AddClip {
                    track: t,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: FRAMES as i64,
                },
            )));
        }
        lane(
            &mut p,
            &mut h,
            t,
            "Authored",
            Some(ids[0]),
            vec![(Tick(0), Tick(960), ids[0])],
        );
        let b = lane(&mut p, &mut h, t, "Audition", Some(ids[1]), vec![]);
        purloom_core::save_atomic(&p, folder.join("project.purloom")).unwrap();
        (t, b)
    }
    fn next(now: &mut f64) -> f64 {
        *now += 0.125;
        *now
    }
    fn wait(
        app: &mut V2HeadlessApp,
        devices: &Devices,
        now: &mut f64,
        mut accept: impl FnMut(&V2HeadlessApp, &Device, &[f32]) -> bool,
    ) -> Device {
        let end = Instant::now() + Duration::from_secs(12);
        loop {
            let dev = devices
                .borrow()
                .last()
                .cloned()
                .expect("the simulated port has been bound");
            dev.clock.advance(60_000_000);
            app.poll_and_sync(next(now));
            if let Some(out) = dev.sim.render(256) {
                if accept(app, &dev, &out) {
                    return dev;
                }
            }
            assert!(
                Instant::now() < end,
                "timed out during simulated live output: {:?}",
                app.studio().audio()
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn enough_playback(app: &V2HeadlessApp) -> bool {
        app.studio()
            .audio()
            .is_some_and(|status| status.state == PlaybackState::Running && !status.compiling)
    }
    fn average(x: &[f32]) -> f32 {
        x.iter().sum::<f32>() / x.len() as f32
    }
    fn play(app: &mut V2HeadlessApp, devices: &Devices, now: &mut f64, want: f32) -> Device {
        app.dispatch_actions(&[V2Action::SetPlayheadTick(96.), V2Action::TogglePlay]);
        wait(app, devices, now, |app, d, x| {
            enough_playback(app)
                && d.sim.telemetry().is_playing()
                && (average(x) - want).abs() < 0.0001
        })
    }

    fn click_solo(app: &mut V2HeadlessApp, now: &mut f64, track: TrackId, take: LaneId) {
        app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
        app.workbench_mut().set_view_mode(ViewMode::Comp);
        app.tick(1440, 960, 1.0, 1.0 / 60.0, &[], next(now));
        assert_eq!(app.vm().selected_track_id, track.0);
        assert!(app.vm().comp_takes.iter().any(|item| item.id == take.0));
        let hit_id = ID_COMP_TAKE_SOLO_BASE.child(take.0);
        let hit = app
            .workbench()
            .hit_stack()
            .get(hit_id)
            .expect("actual Solo hit region")
            .rect;
        let pos = Point::new(hit.x + hit.width / 2., hit.y + hit.height / 2.);
        let time = next(now);
        app.tick(
            1440,
            960,
            1.0,
            1.0 / 60.0,
            &[
                InputEvent::PointerMove { pos, time },
                InputEvent::PointerDown {
                    pos,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time: time + 0.01,
                },
                InputEvent::PointerUp {
                    pos,
                    button: PointerButton::Primary,
                    time: time + 0.03,
                },
            ],
            time + 0.04,
        );
        *now = time + 0.04;
    }
    #[test]
    fn v2_solo_pointer_stop_unsolo_and_open_retire_old_stream() {
        let home = Temp::new("take-audition-v2");
        let old = home.join("old");
        let new = home.join("new");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        let (t, b) = song(&old, 0.125, -0.25);
        let (t2, _) = song(&new, 0.375, -0.5);
        assert_eq!(t, t2);
        let devices = Devices::default();
        let mut app = V2HeadlessApp::open_folder(&old, services(&devices)).unwrap();
        let mut now = 0.0;
        let old = wait(&mut app, &devices, &mut now, |app, _, _| {
            enough_playback(app)
        });
        play(&mut app, &devices, &mut now, 0.125);
        click_solo(&mut app, &mut now, t, b);
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        wait(&mut app, &devices, &mut now, |app, d, data| {
            enough_playback(app)
                && d.sim.telemetry().is_playing()
                && (average(data) + 0.25).abs() < 0.0001
        });
        app.dispatch_actions(&[V2Action::Stop]);
        wait(&mut app, &devices, &mut now, |_, d, data| {
            !d.sim.telemetry().is_playing() && data.iter().all(|x| *x == 0.)
        });
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        click_solo(&mut app, &mut now, t, b);
        assert_eq!(app.studio().audition_take_lane(t), None);
        play(&mut app, &devices, &mut now, 0.125);
        click_solo(&mut app, &mut now, t, b);
        wait(&mut app, &devices, &mut now, |app, _, data| {
            enough_playback(app) && (average(data) + 0.25).abs() < 0.0001
        });
        let generation = app.studio().generation();
        assert!(!app.studio().is_dirty());
        assert!(app
            .studio_mut()
            .request(Request::Open {
                folder: new.clone()
            })
            .message
            .is_none());
        let current = wait(&mut app, &devices, &mut now, |app, d, _| {
            d.folder == new && app.studio().generation() != generation && enough_playback(app)
        });
        assert_eq!(app.studio().audition_take_lane(t2), None);
        assert_eq!(old.sim.live_streams(), 0);
        assert!(old.sim.render(256).is_none());
        assert_eq!(current.folder, new);
        play(&mut app, &devices, &mut now, 0.375);
        println!("AUDITION56_V2_PCM A→B, Stop=0, disable→A, replaced→new A, old stream retired");
    }

    #[test]
    fn save_as_never_serializes_or_republishes_the_selected_take() {
        let home = Temp::new("take-audition-save-as");
        let root = home.join("song");
        fs::create_dir(&root).unwrap();
        let (t, b) = song(&root, 0.125, -0.25);
        let copy = home.join("copy");
        let devices = Devices::default();
        let mut app = V2HeadlessApp::open_folder(&root, services(&devices)).unwrap();
        let mut now = 0.;
        let old = wait(&mut app, &devices, &mut now, |app, _, _| {
            enough_playback(app)
        });
        let tracks = app.studio().project().take_lanes().clone();
        click_solo(&mut app, &mut now, t, b);
        play(&mut app, &devices, &mut now, -0.25);
        assert!(!app.studio().is_dirty());
        let generation = app.studio().generation();
        app.studio_mut().save_as(copy.clone()).unwrap();
        let _ = wait(&mut app, &devices, &mut now, |app, d, _| {
            d.folder == copy && app.studio().generation() != generation && enough_playback(app)
        });
        assert_eq!(app.studio().audition_take_lane(t), None);
        assert_eq!(app.studio().project().take_lanes(), &tracks);
        let saved = purloom_core::open_project(&copy.join("project.purloom"))
            .unwrap()
            .project;
        assert_eq!(saved.take_lanes(), &tracks);
        assert_eq!(old.sim.live_streams(), 0);
        assert!(old.sim.render(256).is_none());
        play(&mut app, &devices, &mut now, 0.125);
        println!("AUDITION56_SAVEAS_PCM A saved, new A heard, old stream retired");
    }

    fn file_samples(path: &Path) -> Vec<u32> {
        let mut reader = WavReader::new(BufReader::new(fs::File::open(path).unwrap())).unwrap();
        let mut block = [0.; 2048];
        let mut words = Vec::new();
        loop {
            let frames = reader.read_frames(&mut block).unwrap();
            if frames == 0 {
                return words;
            }
            words.extend(block[..frames * 2].iter().map(|v| v.to_bits()));
        }
    }
    #[test]
    fn offline_export_and_freeze_print_the_authored_comp_while_solo_is_audible() {
        let home = Temp::new("take-audition-offline");
        let root = home.path().to_owned();
        let (t, b) = song(&root, 0.125, -0.25);
        let devices = Devices::default();
        let mut app = V2HeadlessApp::open_folder(&root, services(&devices)).unwrap();
        let mut now = 0.;
        let _ = wait(&mut app, &devices, &mut now, |app, _, _| {
            enough_playback(app)
        });
        click_solo(&mut app, &mut now, t, b);
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        play(&mut app, &devices, &mut now, -0.25);
        let output = root.join("only-test-export.wav");
        let r = app.studio_mut().start_export(ExportRequest {
            output: output.clone(),
            engine_rate: RATE,
            rate: ExportRate::Hz(RATE),
            format: OutputFormat::Float32,
            dither: None,
            range: ExportRange::Ticks(Tick(0)..Tick(960)),
        });
        assert!(r.message.is_none(), "{:?}", r.message);
        let until = Instant::now() + Duration::from_secs(12);
        let mut finished = false;
        while !finished {
            app.studio_mut().poll(next(&mut now));
            for ev in app.studio_mut().take_events() {
                match ev {
                    StudioEvent::ExportFinished(out) => {
                        assert_eq!(out.path, output);
                        assert_eq!(out.audible_errors, 0);
                        finished = true;
                    }
                    StudioEvent::ExportFailed(err) => panic!("{err:?}"),
                    _ => {}
                }
            }
            assert!(Instant::now() < until, "export never completed");
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        let x = file_samples(&output);
        assert_eq!(x.len(), FRAMES * 2);
        assert!(x[4096..6144].iter().all(|&v| f32::from_bits(v) > 0.03));
        app.dispatch_actions(&[V2Action::Stop]);
        let _ = wait(&mut app, &devices, &mut now, |_, d, x| {
            !d.sim.telemetry().is_playing() && x.iter().all(|x| *x == 0.)
        });
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        let freeze = app
            .studio_mut()
            .freeze_track(
                t,
                FreezeOptions::default()
                    .with_tail_seconds(0.0)
                    .with_sample_rate(RATE),
            )
            .unwrap();
        let y = file_samples(&root.join(freeze.rel_path));
        assert_eq!(y, x, "printed comp must use authored audio, not audition");
        assert_eq!(app.studio().audition_take_lane(t), None);
        println!("AUDITION56_OFFLINE_PCM full {} frames / {} words: export and freeze identical authored A, live had B", FRAMES, x.len());
    }

    fn make_budget_audition_source(
        folder: &Path,
        project: &mut Project,
        history: &mut History,
        track_id: TrackId,
        name: &str,
        stereo: [f32; 2],
        frames: usize,
        warp_end: Option<i64>,
    ) -> ClipId {
        use purloom_core::{ClipWarpSpec, WarpPin, WarpStretchMode};

        let path = folder.join(format!("{name}.wav"));
        let samples: Vec<_> = (0..frames).flat_map(|_| stereo).collect();
        fs::write(
            &path,
            encode_wav(&samples, 2, RATE, OutputFormat::Float32, Dither::None).unwrap(),
        )
        .unwrap();
        let media = import_wav_into(folder, &path, project).unwrap();
        let asset = AssetId(add(project, history, media.add_asset()));
        let clip = ClipId(add(
            project,
            history,
            Command::AddClip {
                track: track_id,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: frames as i64,
            },
        ));
        if let Some(end) = warp_end {
            run(
                project,
                history,
                Command::SetClipWarpSpec {
                    clip,
                    warp: Some(ClipWarpSpec {
                        mode: WarpStretchMode::RePitch,
                        pins: vec![
                            WarpPin {
                                source_frame: 0,
                                song_tick: Tick(0),
                                locked: true,
                            },
                            WarpPin {
                                source_frame: frames as u64,
                                song_tick: Tick(end),
                                locked: true,
                            },
                        ],
                    }),
                },
            );
        }
        clip
    }

    fn make_budget_audition_song(folder: &Path, aggregate: bool) -> (TrackId, LaneId, [f32; 2]) {
        use purloom_core::EdgeFades;

        let mut p = Project::new();
        let mut h = History::new();
        let target = track(&mut p, &mut h, "Audition track");
        run(
            &mut p,
            &mut h,
            Command::SetEdgeFades(EdgeFades {
                length_us: 0,
                ..EdgeFades::LEGACY
            }),
        );
        run(
            &mut p,
            &mut h,
            Command::SetLoopRange(Some(LoopRange {
                start: Tick(64),
                end: Tick(128),
            })),
        );
        let a = make_budget_audition_source(
            folder,
            &mut p,
            &mut h,
            target,
            "authored-left",
            [0.125, 0.],
            FRAMES,
            None,
        );
        let b = make_budget_audition_source(
            folder,
            &mut p,
            &mut h,
            target,
            "preview-left",
            [-0.25, 0.],
            4000,
            Some(if aggregate { 160_000 } else { 300_000 }),
        );
        lane(
            &mut p,
            &mut h,
            target,
            "Authored A",
            Some(a),
            vec![(Tick(0), Tick(960), a)],
        );
        let audition = lane(&mut p, &mut h, target, "Warp audition B", Some(b), vec![]);
        let mut expect = [0.125, 0.];
        if aggregate {
            let ordinary = track(&mut p, &mut h, "Independent playing take");
            let c = make_budget_audition_source(
                folder,
                &mut p,
                &mut h,
                ordinary,
                "authored-right",
                [0., 0.375],
                4000,
                Some(100_000),
            );
            lane(
                &mut p,
                &mut h,
                ordinary,
                "Authored C",
                Some(c),
                vec![(Tick(0), Tick(100_000), c)],
            );
            expect[1] = 0.375;
        }
        purloom_core::save_atomic(&p, folder.join("project.purloom")).unwrap();
        (target, audition, expect)
    }

    fn assert_refused_budget_audition(aggregate: bool) {
        let home = Temp::new("take-audition-budget-refusal");
        let (track, take, expected) = make_budget_audition_song(home.path(), aggregate);
        let devices = Devices::default();
        let mut app = V2HeadlessApp::open_folder(home.path(), services(&devices)).unwrap();
        let mut now = 0.;
        let _ = wait(&mut app, &devices, &mut now, |app, _, _| {
            enough_playback(app)
        });
        app.dispatch_actions(&[V2Action::ToggleLoop]);
        play(
            &mut app,
            &devices,
            &mut now,
            (expected[0] + expected[1]) * 0.5,
        );

        let authored = purloom_core::save_to_string(app.studio().project());
        let undo = app.studio().history().undo_len();
        let redo = app.studio().history().redo_len();
        assert!(!app.studio().is_dirty());
        let _ = app.take_notices();
        click_solo(&mut app, &mut now, track, take);
        let needed = if aggregate { "52000000" } else { "60000000" };
        let mut observed_audio = false;
        wait(&mut app, &devices, &mut now, |app, device, frames| {
            if device.sim.telemetry().is_playing() && !frames.is_empty() {
                assert!(
                    frames.chunks_exact(2).all(|s| {
                        (s[0] - expected[0]).abs() < 0.0001 && (s[1] - expected[1]).abs() < 0.0001
                    }),
                    "the refused preview published B or dropped an authored channel: {:?}",
                    &frames[..4]
                );
                observed_audio = true;
            }
            observed_audio
                && enough_playback(app)
                && app.notices().iter().any(|line| {
                    line.contains(needed)
                        || (line.contains("试听")
                            && (line.contains("预算") || line.contains("上限")))
                })
        });
        assert_eq!(app.studio().audition_take_lane(track), None);
        assert!(!app.vm().comp_audition);
        assert!(
            app.vm().comp_takes.iter().any(|lane| lane.id == take.0)
                && app.vm().comp_takes.iter().all(|lane| !lane.solo)
        );
        assert_eq!(
            purloom_core::save_to_string(app.studio().project()),
            authored
        );
        assert_eq!(
            (
                app.studio().history().undo_len(),
                app.studio().history().redo_len()
            ),
            (undo, redo)
        );
        assert!(!app.studio().is_dirty());
    }

    #[test]
    fn an_oversized_single_warp_take_refuses_preview_without_silencing_a() {
        assert_refused_budget_audition(false);
    }

    #[test]
    fn an_individually_valid_preview_cannot_silence_the_other_tracks_take() {
        assert_refused_budget_audition(true);
    }

    #[test]
    fn v2_take_audition_does_not_refuse_an_unrelated_untriggered_missing_launcher_file() {
        use purloom_core::LauncherSlot;
        use purloom_engine::LauncherSource;

        let home = Temp::new("take-audition-unrelated-missing-launcher");
        let (t, b) = song(home.path(), 0.125, -0.25);
        let project_path = home.join("project.purloom");
        let mut p = purloom_core::open_project(&project_path).unwrap().project;
        let mut h = History::new();
        let untouched = track(&mut p, &mut h, "Unrelated launcher");
        let path = home.join("missing-launcher.wav");
        fs::write(
            &path,
            encode_wav(
                &vec![0.375; FRAMES],
                1,
                RATE,
                OutputFormat::Float32,
                Dither::None,
            )
            .unwrap(),
        )
        .unwrap();
        let imported = import_wav_into(home.path(), &path, &p).unwrap();
        let asset = AssetId(add(&mut p, &mut h, imported.add_asset()));
        let clip = ClipId(add(
            &mut p,
            &mut h,
            Command::AddClip {
                track: untouched,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: FRAMES as i64,
            },
        ));
        let slot = LauncherSlot {
            track: untouched,
            scene: 0,
        };
        run(&mut p, &mut h, Command::CopyToLauncher { clip, slot });
        run(&mut p, &mut h, Command::RemoveClip { id: clip });
        assert!(p.launcher_slots().contains_key(&slot));
        assert!(p.clips().values().all(|clip| clip.asset != asset));
        fs::remove_file(home.join(&imported.rel_path)).unwrap();
        run(
            &mut p,
            &mut h,
            Command::SetLoopRange(Some(LoopRange {
                start: Tick(64),
                end: Tick(128),
            })),
        );
        purloom_core::save_atomic(&p, &project_path).unwrap();

        let devices = Devices::default();
        let mut app = V2HeadlessApp::open_folder(home.path(), services(&devices)).unwrap();
        let mut now = 0.;
        wait(&mut app, &devices, &mut now, |app, _, _| {
            enough_playback(app)
                && app.notices().iter().any(|line| {
                    line.contains(&imported.rel_path) && line.contains("the audio file is missing")
                })
        });
        assert_eq!(
            app.studio().launcher_state(untouched).source,
            LauncherSource::Arranger
        );
        app.dispatch_actions(&[V2Action::ToggleLoop]);
        play(&mut app, &devices, &mut now, 0.125);

        let authored = purloom_core::save_to_string(app.studio().project());
        let undo = app.studio().history().undo_len();
        let redo = app.studio().history().redo_len();
        click_solo(&mut app, &mut now, t, b);
        wait(&mut app, &devices, &mut now, |app, d, x| {
            assert!(
                !app.notices()
                    .iter()
                    .any(|line| line.contains("无法切换 take 试听")),
                "an unrelated missing launcher file must not refuse the audition"
            );
            enough_playback(app)
                && d.sim.telemetry().is_playing()
                && (average(x) + 0.25).abs() < 0.0001
        });
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        assert!(app.vm().comp_audition);
        assert_eq!(
            app.studio().launcher_state(untouched).source,
            LauncherSource::Arranger
        );

        click_solo(&mut app, &mut now, t, b);
        wait(&mut app, &devices, &mut now, |app, d, x| {
            enough_playback(app)
                && d.sim.telemetry().is_playing()
                && (average(x) - 0.125).abs() < 0.0001
        });
        assert_eq!(app.studio().audition_take_lane(t), None);
        assert!(!app.vm().comp_audition);
        assert_eq!(
            purloom_core::save_to_string(app.studio().project()),
            authored
        );
        assert_eq!(
            (
                app.studio().history().undo_len(),
                app.studio().history().redo_len()
            ),
            (undo, redo)
        );
        assert!(!app.studio().is_dirty());
    }

    const STOPPED_TAKE_REFUSAL: &str = "test: stopped take audition refused";

    #[derive(Default)]
    struct StoppedTakeBuild {
        requested: Option<u64>,
        installed: Option<u64>,
        ready: Option<(u64, bool)>,
        refusal: Option<(u64, String)>,
        compiling: bool,
        playing: bool,
    }

    struct StoppedTakePort(Rc<RefCell<StoppedTakeBuild>>);

    impl PlaybackPort for StoppedTakePort {
        fn play_from(&mut self, _: Tick) {
            self.0.borrow_mut().playing = true;
        }

        fn stop(&mut self) -> Tick {
            self.0.borrow_mut().playing = false;
            Tick(0)
        }

        fn seek(&mut self, _: Tick) {}
        fn set_loop(&mut self, _: Option<LoopRange>) {}

        fn project_changed(&mut self, _: &Project, _: &ChangeSet) {
            let mut build = self.0.borrow_mut();
            if build.requested.take().is_some() {
                build.compiling = true;
            }
        }

        fn preview_project_changed(&mut self, _: &Project, _: &Project, _: &ChangeSet, token: u64) {
            let mut build = self.0.borrow_mut();
            build.requested = Some(token);
            build.compiling = true;
        }

        fn try_take_rejection(&mut self, _: &PlaybackStatus) -> Option<(u64, String)> {
            self.0.borrow_mut().refusal.take()
        }

        fn poll(&mut self) {
            let mut build = self.0.borrow_mut();
            if let Some((token, rejected)) = build.ready.take() {
                build.compiling = false;
                build.installed = (!rejected && build.requested == Some(token)).then_some(token);
                if rejected {
                    build.refusal = Some((token, STOPPED_TAKE_REFUSAL.to_owned()));
                }
            }
        }

        fn status(&mut self) -> PlaybackStatus {
            let build = self.0.borrow();
            PlaybackStatus {
                state: PlaybackState::Running,
                rate: Some(RATE),
                buffer_frames: Some(256),
                muted: false,
                cpu_pct: 0.,
                latency_ms: 0.,
                playing: build.playing,
                position: Tick(0),
                compiling: build.compiling,
                deadline_misses: 0,
                late_callbacks: 0,
                max_callback_ns: 0,
                notices: vec![],
                banner: None,
            }
        }

        fn take_peaks(&mut self) -> [f32; 2] {
            [0.; 2]
        }
    }

    fn stopped_take_fixture() -> (Case, Rc<RefCell<StoppedTakeBuild>>) {
        let mut test = case(Fixture::Modern);
        let build = Rc::new(RefCell::new(StoppedTakeBuild::default()));
        test.s
            .attach_playback(Box::new(StoppedTakePort(build.clone())));
        let idle = test.s.poll(0.);
        assert!(!idle.wants_frame && idle.wake_at.is_none());
        assert!(!test.s.audio().unwrap().playing);
        let _ = test.s.take_events();
        (test, build)
    }

    fn stopped_take_wake(s: &mut Studio, now: f64) -> f64 {
        let after_action = s.poll(now);
        assert!(
            after_action.wants_frame || after_action.wake_at.is_some(),
            "the stopped window would sleep before polling the take build"
        );
        after_action.wake_at.unwrap_or(now + 0.125)
    }

    #[test]
    fn stopped_take_audition_and_unsolo_complete_without_further_input() {
        let (mut test, build) = stopped_take_fixture();
        let (s, track) = (&mut test.s, test.track);
        let before = purloom_core::save_to_string(s.project());

        s.set_audition_take_lane(track, Some(1));
        let token = build.borrow().requested.expect("audition build");
        let wake = stopped_take_wake(s, 0.);
        build.borrow_mut().ready = Some((token, false));
        s.poll(wake);
        assert_eq!(build.borrow().installed, Some(token));
        assert_eq!(s.audition_take_lane(track), Some(1));
        assert!(!s.audio().unwrap().playing);

        s.set_audition_take_lane(track, None);
        assert_eq!(build.borrow().requested, None);
        let wake = stopped_take_wake(s, wake);
        build.borrow_mut().ready = Some((token, false));
        s.poll(wake);
        assert_eq!(build.borrow().installed, None);
        assert_eq!(s.audition_take_lane(track), None);
        assert!(!s.audio().unwrap().playing);
        assert_eq!(purloom_core::save_to_string(s.project()), before);
    }

    #[test]
    fn stopped_take_refusal_notifies_unless_unsolo_already_cancelled_it() {
        for cancel in [false, true] {
            let (mut test, build) = stopped_take_fixture();
            let (s, track) = (&mut test.s, test.track);
            let before = purloom_core::save_to_string(s.project());
            s.set_audition_take_lane(track, Some(1));
            let token = build.borrow().requested.expect("audition build");
            if cancel {
                s.set_audition_take_lane(track, None);
            }
            let wake = stopped_take_wake(s, 0.);
            build.borrow_mut().ready = Some((token, true));
            s.poll(wake);

            assert_eq!(s.audition_take_lane(track), None);
            assert!(!s.audio().unwrap().playing);
            assert_eq!(purloom_core::save_to_string(s.project()), before);
            let notices = s.take_events().into_iter().filter(|event| {
                matches!(
                    event,
                    StudioEvent::Notice { text, .. } if text == STOPPED_TAKE_REFUSAL
                )
            });
            assert_eq!(notices.count(), if cancel { 0 } else { 1 });
        }
    }

    fn cache_busy_warp(points: impl IntoIterator<Item = (u64, i64)>) -> purloom_core::ClipWarpSpec {
        purloom_core::ClipWarpSpec {
            mode: purloom_core::WarpStretchMode::RePitch,
            pins: points
                .into_iter()
                .map(|(source_frame, tick)| purloom_core::WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .collect(),
        }
    }

    fn cache_busy_source(
        folder: &Path,
        p: &mut Project,
        h: &mut History,
        track: TrackId,
        name: &str,
        samples: &[f32],
    ) -> ClipId {
        let path = folder.join(format!("{name}.wav"));
        fs::write(
            &path,
            encode_wav(samples, 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
        )
        .unwrap();
        let imported = import_wav_into(folder, &path, p).unwrap();
        let asset = AssetId(add(p, h, imported.add_asset()));
        ClipId(add(
            p,
            h,
            Command::AddClip {
                track,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: samples.len() as i64,
            },
        ))
    }

    #[test]
    fn v2_take_audition_retires_a_busy_preview_before_restoring_the_authored_warp() {
        retire_audition(true);
    }

    #[test]
    fn v2_manual_unsolo_retries_after_the_old_preview_leaves_the_cache() {
        retire_audition(false);
    }

    fn fill_untriggered_warp_cache(
        folder: &Path,
        p: &mut Project,
        h: &mut History,
        count: u32,
    ) -> TrackId {
        use purloom_core::LauncherSlot;
        let fillers = track(p, h, "Other track with untriggered short launcher warps");
        let seed = cache_busy_source(folder, p, h, fillers, "seed", &[0.0; 2048]);
        for n in 0..count {
            let slot = LauncherSlot {
                track: fillers,
                scene: n,
            };
            run(p, h, Command::CopyToLauncher { clip: seed, slot });
            let clip = p.launcher_slots()[&slot].id();
            run(
                p,
                h,
                Command::SetClipWarpSpec {
                    clip,
                    warp: Some(cache_busy_warp([(0, 0), (u64::from(n) + 1, 1), (2048, 2)])),
                },
            );
        }
        run(p, h, Command::RemoveClip { id: seed });
        fillers
    }

    fn retire_audition(reject: bool) {
        use purloom_audio_io::StretchFailure;
        use purloom_engine::{DiagnosticKind, Subject};

        let home = Temp::new("take-audition-cache-busy-authored-restore");
        let (t, b) = song(home.path(), 0.125, -0.25);
        let file = home.join("project.purloom");
        let mut p = purloom_core::open_project(&file).unwrap().project;
        let mut h = History::new();
        let a = p
            .take_lanes()
            .values()
            .find(|lane| lane.track == t && !lane.active_ranges.is_empty())
            .unwrap()
            .id;
        let a_clip = p.take_lanes()[&a].source_clip.unwrap();
        let b_clip = p.take_lanes()[&b].source_clip.unwrap();
        let c_clip =
            cache_busy_source(home.path(), &mut p, &mut h, t, "over-budget", &[0.75; 4000]);
        let c = lane(
            &mut p,
            &mut h,
            t,
            "Over-budget take C",
            Some(c_clip),
            vec![],
        );
        fill_untriggered_warp_cache(home.path(), &mut p, &mut h, 1023);
        for (clip, warp) in [
            (b_clip, cache_busy_warp([(0, 0), (FRAMES as u64, 960)])),
            (c_clip, cache_busy_warp([(0, 0), (4000, 300_000)])),
        ] {
            run(
                &mut p,
                &mut h,
                Command::SetClipWarpSpec {
                    clip,
                    warp: Some(warp),
                },
            );
        }
        run(
            &mut p,
            &mut h,
            Command::SetLoopRange(Some(LoopRange {
                start: Tick(64),
                end: Tick(128),
            })),
        );
        purloom_core::save_atomic(&p, &file).unwrap();

        let warped_a = cache_busy_warp([(0, 0), (FRAMES as u64, 960)]);
        {
            let mut store = AssetStore::new(home.path().to_owned(), DEFAULT_BUDGET_BYTES);
            let registry = ModuleRegistry::builtin();
            let mut build =
                |model: &Project| compile_live(model, &mut store, &registry, RATE).unwrap();
            let select = |take_lane, clip, end| {
                let mut model = p.snapshot();
                model
                    .apply(Command::Batch(vec![
                        Command::SetCompRegion {
                            take_lane: a,
                            active_ranges: vec![],
                        },
                        Command::SetCompRegion {
                            take_lane,
                            active_ranges: vec![(Tick(0), Tick(end), clip)],
                        },
                    ]))
                    .unwrap();
                model
            };
            let assert_no_errors = |built: &purloom_engine::Compiled| {
                assert!(
                    !built
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Severity::Error),
                    "{:?}",
                    built.diagnostics
                );
            };
            let live_b = build(&select(b, b_clip, 960));
            assert_no_errors(&live_b);
            let bad_c = build(&select(c, c_clip, 300_000));
            assert!(
                bad_c.diagnostics.iter().any(|d| {
                    d.subject == Subject::Clip(c_clip)
                        && matches!(
                            &d.kind,
                            DiagnosticKind::Stretch(StretchFailure::PcmBudget {
                                needed: 60_000_000,
                                ..
                            })
                        )
                }),
                "{:?}",
                bad_c.diagnostics
            );
            drop(bad_c);

            let mut authored = p.snapshot();
            authored
                .apply(Command::SetClipWarpSpec {
                    clip: a_clip,
                    warp: Some(warped_a.clone()),
                })
                .unwrap();
            let busy_a = build(&authored);
            assert!(
                busy_a.diagnostics.iter().any(|d| {
                    d.subject == Subject::Clip(a_clip)
                        && d.kind == DiagnosticKind::Stretch(StretchFailure::CacheBusy)
                }),
                "{:?}",
                busy_a.diagnostics
            );
            drop((busy_a, live_b));
            assert_no_errors(&build(&authored));
        }

        let devices = Devices::default();
        let mut app = V2HeadlessApp::open_folder(home.path(), services(&devices)).unwrap();
        let mut now = 0.;
        wait(&mut app, &devices, &mut now, |app, _, _| {
            enough_playback(app)
        });
        app.dispatch_actions(&[V2Action::ToggleLoop]);
        play(&mut app, &devices, &mut now, 0.125);
        click_solo(&mut app, &mut now, t, b);
        wait(&mut app, &devices, &mut now, |app, d, x| {
            enough_playback(app)
                && d.sim.telemetry().is_playing()
                && (average(x) + 0.25).abs() < 0.0001
        });

        assert!(
            app.studio_mut()
                .set_clip_warp_spec(a_clip, Some(warped_a))
                .changed
        );
        wait(&mut app, &devices, &mut now, |app, d, x| {
            enough_playback(app)
                && d.sim.telemetry().is_playing()
                && (average(x) + 0.25).abs() < 0.0001
        });
        assert_eq!(app.studio().audition_take_lane(t), Some(1));
        let authored = purloom_core::save_to_string(app.studio().project());
        let undo = app.studio().history().undo_len();
        let redo = app.studio().history().redo_len();
        let _ = app.take_notices();
        click_solo(&mut app, &mut now, t, if reject { c } else { b });

        let mut falsely_restored = 0;
        wait(&mut app, &devices, &mut now, |app, d, x| {
            if !enough_playback(app) || !d.sim.telemetry().is_playing() {
                return false;
            }
            let reported_restored = app.notices().iter().any(|s| s.contains("已恢复工程合成"));
            if (!reject || reported_restored) && x.iter().all(|sample| sample.abs() < 0.0001) {
                falsely_restored += 1;
                assert!(
                    falsely_restored < 4,
                    "authored A is still silent after leaving the preview: {:?}",
                    app.notices()
                );
            }
            app.studio().audition_take_lane(t).is_none()
                && x.iter().all(|sample| (*sample - 0.125).abs() < 0.0001)
        });
        assert!(!app.vm().comp_audition);
        assert_eq!(
            purloom_core::save_to_string(app.studio().project()),
            authored
        );
        assert_eq!(
            (
                app.studio().history().undo_len(),
                app.studio().history().redo_len()
            ),
            (undo, redo)
        );
        assert!(app.studio().is_dirty());
    }

    #[test]
    fn v2_take_audition_ignores_a_muted_tracks_missing_file_but_rejects_an_active_use() {
        use purloom_core::TrackMix;

        const MISSING: &str = "audio/audition-muted-missing-66.wav";
        for (shared, selected_uses_missing) in [(true, false), (true, true), (false, false)] {
            let home = Temp::new("take-audition-muted-missing");
            let (t, healthy) = song(home.path(), 0.125, -0.25);
            let project_path = home.join("project.purloom");
            let mut p = purloom_core::open_project(&project_path).unwrap().project;
            let mut h = History::new();
            let muted = track(&mut p, &mut h, "Muted missing recording");
            run(
                &mut p,
                &mut h,
                Command::SetTrackMix {
                    id: muted,
                    mix: TrackMix {
                        mute: true,
                        ..TrackMix::default()
                    },
                },
            );
            let missing = AssetId(add(
                &mut p,
                &mut h,
                Command::AddAsset {
                    rel_path: MISSING.to_owned(),
                    content_hash: "6".repeat(64),
                    channels: 1,
                    sample_rate: RATE,
                    frames: FRAMES as i64,
                },
            ));
            let add_missing = |p: &mut Project, h: &mut History, track| {
                ClipId(add(
                    p,
                    h,
                    Command::AddClip {
                        track,
                        asset: missing,
                        start: Tick(0),
                        source_offset: 0,
                        source_frames: FRAMES as i64,
                    },
                ))
            };
            add_missing(&mut p, &mut h, muted);
            let selected = if shared {
                let bad = add_missing(&mut p, &mut h, t);
                let alternate = lane(
                    &mut p,
                    &mut h,
                    t,
                    "Take from missing recording",
                    Some(bad),
                    vec![],
                );
                if selected_uses_missing {
                    alternate
                } else {
                    healthy
                }
            } else {
                healthy
            };
            run(
                &mut p,
                &mut h,
                Command::SetLoopRange(Some(LoopRange {
                    start: Tick(64),
                    end: Tick(128),
                })),
            );
            if shared && !selected_uses_missing {
                let mut store = AssetStore::new(home.path().to_owned(), DEFAULT_BUDGET_BYTES);
                let compiled =
                    compile_live(&p, &mut store, &ModuleRegistry::builtin(), RATE).unwrap();
                let missing = |d: &purloom_engine::Diagnostic| {
                    d.subject == purloom_engine::Subject::Asset(missing)
                        && d.kind
                            == purloom_engine::DiagnosticKind::AssetUnavailable(
                                purloom_audio_io::AssetFailure::Missing,
                            )
                };
                assert!(compiled.diagnostics.iter().any(missing));
                assert!(
                    !purloom_engine::audible_errors(&p, &compiled.diagnostics)
                        .into_iter()
                        .any(missing),
                    "an inactive take sharing a missing file was treated as audible"
                );
            }
            purloom_core::save_atomic(&p, &project_path).unwrap();
            assert!(!home.join(MISSING).exists());

            let devices = Devices::default();
            let mut app = V2HeadlessApp::open_folder(home.path(), services(&devices)).unwrap();
            let mut now = 0.;
            wait(&mut app, &devices, &mut now, |app, _, _| {
                enough_playback(app)
            });
            app.dispatch_actions(&[V2Action::ToggleLoop]);
            play(&mut app, &devices, &mut now, 0.125);
            let before = purloom_core::save_to_string(app.studio().project());
            let _ = app.take_notices();

            click_solo(&mut app, &mut now, t, selected);
            wait(&mut app, &devices, &mut now, |app, device, pcm| {
                let refusal = app
                    .notices()
                    .iter()
                    .find(|line| line.contains("无法切换 take 试听"));
                if selected_uses_missing {
                    if device.sim.telemetry().is_playing() {
                        assert!(pcm.iter().all(|sample| (*sample - 0.125).abs() < 0.0001));
                    }
                    enough_playback(app)
                        && app.studio().audition_take_lane(t).is_none()
                        && refusal.is_some_and(|line| line.contains(MISSING))
                } else {
                    assert!(
                        refusal.is_none(),
                        "a muted track refused a healthy audition: {refusal:?}"
                    );
                    enough_playback(app)
                        && device.sim.telemetry().is_playing()
                        && pcm.iter().all(|sample| (*sample + 0.25).abs() < 0.0001)
                }
            });
            assert_eq!(
                app.studio().audition_take_lane(t),
                if selected_uses_missing { None } else { Some(1) }
            );
            assert_eq!(purloom_core::save_to_string(app.studio().project()), before);
        }
    }
    #[test]
    fn one_cache_retry_waits_for_the_swapped_out_pcm_still_fading_in_the_current_plan() {
        use purloom_app::{live_compile, DeviceSelector, Published, Reported};
        use purloom_core::LauncherSlot;
        use std::sync::{mpsc, Mutex};
        let home = Temp::new("take-73-release-tail");
        let (t, b) = song(home.path(), 0.125, -0.25);
        let mut p = purloom_core::open_project(&home.join("project.purloom"))
            .unwrap()
            .project;
        let mut h = History::new();
        let a = p
            .take_lanes()
            .values()
            .find(|l| l.track == t && !l.active_ranges.is_empty())
            .unwrap()
            .id;
        let a_clip = p.take_lanes()[&a].source_clip.unwrap();
        let b_clip = p.take_lanes()[&b].source_clip.unwrap();
        fill_untriggered_warp_cache(home.path(), &mut p, &mut h, 1023);
        let warp = cache_busy_warp([(0, 0), (FRAMES as u64, 960)]);
        run(
            &mut p,
            &mut h,
            Command::SetClipWarpSpec {
                clip: b_clip,
                warp: Some(warp.clone()),
            },
        );
        let mut preview = p.snapshot();
        preview
            .apply(Command::Batch(vec![
                Command::SetCompRegion {
                    take_lane: a,
                    active_ranges: vec![],
                },
                Command::SetCompRegion {
                    take_lane: b,
                    active_ranges: vec![(Tick(0), Tick(960), b_clip)],
                },
            ]))
            .unwrap();
        let published: Published = Arc::new(Mutex::new(Arc::new(preview)));
        let reported = Reported::default();
        let mut compile = live_compile(published.clone(), reported.clone(), home.path().to_owned());
        let (tx, rx) = mpsc::channel();
        let mut parts = sim::parts(RATE, false);
        parts.compile = Box::new(move |rate| {
            let result = compile(rate);
            tx.send(()).unwrap();
            result
        });
        let mut rig = parts.start(DeviceSelector::Default);
        let start = rig.running();
        assert_eq!(start.counters.swaps, 0);
        rx.try_recv().unwrap();
        assert!(reported.lock().unwrap().is_empty());
        rig.session.seek(2700).unwrap();
        rig.session.play().unwrap();
        for _ in 0..20 {
            rig.sim.render(64).unwrap();
        }
        let rendered = rig.sim.render(64).unwrap();
        assert!(rendered.iter().all(|x| (*x + 0.25).abs() < 0.0001));
        p.apply(Command::Batch(vec![
            Command::SetClipWarpSpec {
                clip: a_clip,
                warp: Some(warp),
            },
            Command::SetClipMixProps {
                clip: b_clip,
                props: Some(purloom_core::ClipMixProps {
                    muted: true,
                    ..Default::default()
                }),
            },
        ]))
        .unwrap();
        *published.lock().unwrap() = Arc::new(p.snapshot());
        rig.session.edited();
        rig.until("an authored swap", |s| s.counters.swaps == 1);
        rx.try_recv().unwrap();
        let errors = reported.lock().unwrap().clone();
        assert!(
            errors
                .iter()
                .any(|e| e.contains("holding the stretch cache")),
            "{:?}",
            errors
        );
        let release = rig.sim.render(64).unwrap();
        assert!(
            release[0] < -0.2 && release[126] > release[0] && release[126] < -0.1,
            "not a release: {} -> {}",
            release[0],
            release[126]
        );
        rig.session.tick();
        let early = rx.recv_timeout(Duration::from_millis(200)).is_ok();
        if early {
            rig.until("an early retry", |s| s.counters.swaps == 2);
        }
        for _ in 0..32 {
            rig.sim.render(64).unwrap();
            rig.session.tick();
        }
        let status = rig.idle();
        assert_eq!(status.counters.swaps, 2);
        for _ in 0..20 {
            rig.sim.render(64).unwrap();
        }
        let final_pcm = rig.sim.render(64).unwrap();
        let errors = reported.lock().unwrap().clone();

        assert!(
            final_pcm.iter().all(|x| (*x - 0.125).abs() < 0.0001),
            "A remained silent after B released: {errors:?}"
        );
        assert!(!early && errors.is_empty());
    }

    #[test]
    fn cache_retry_is_bounded_even_when_the_new_plan_would_need_1025_entries() {
        use purloom_app::{live_compile, DeviceSelector, Published, Reported, SessionState};
        use purloom_core::LauncherSlot;
        use std::sync::Mutex;
        let home = Temp::new("take-audition-1025-no-spin");
        let (track_id, _) = song(home.path(), 0.125, -0.25);
        let mut p = purloom_core::open_project(&home.join("project.purloom"))
            .unwrap()
            .project;
        let mut h = History::new();
        let a = p
            .take_lanes()
            .values()
            .find(|lane| lane.track == track_id && !lane.active_ranges.is_empty())
            .unwrap()
            .source_clip
            .unwrap();
        let slots = fill_untriggered_warp_cache(home.path(), &mut p, &mut h, 1024);
        let published: Published = Arc::new(Mutex::new(Arc::new(p.snapshot())));
        let reported = Reported::default();
        let mut parts = sim::parts(RATE, false);
        parts.compile = live_compile(published.clone(), reported.clone(), home.path().to_owned());
        let mut rig = parts.start(DeviceSelector::Default);
        let start = rig.running();
        assert_eq!(start.counters.swaps, 0);
        assert!(reported.lock().unwrap().is_empty());
        let settle = |rig: &mut sim::Rig, expected: u64| {
            let end = Instant::now() + Duration::from_secs(12);
            let mut idle = 0;
            while idle < 12 {
                rig.clock.advance(6_000_000);
                rig.sim.render(256).unwrap();
                rig.session.tick();
                let status = rig.session.status();
                assert_eq!(status.state, SessionState::Running);
                assert_eq!(status.counters.compile_errors, 0);
                assert!(
                    status.counters.swaps <= expected,
                    "repeated retry: {:?}",
                    status
                );
                if status.compiling {
                    idle = 0;
                } else {
                    idle += 1;
                }
                assert!(
                    Instant::now() < end,
                    "cache retry never settled: {:?}",
                    status
                );
                std::thread::yield_now();
            }
            assert_eq!(rig.session.status().counters.swaps, expected);
        };
        run(
            &mut p,
            &mut h,
            Command::SetClipWarpSpec {
                clip: a,
                warp: Some(cache_busy_warp([(0, 0), (FRAMES as u64, 960)])),
            },
        );
        *published.lock().unwrap() = Arc::new(p.snapshot());
        rig.session.edited();
        settle(&mut rig, 2);
        let errors = reported.lock().unwrap().clone();
        assert!(
            errors
                .iter()
                .any(|e| e.contains("holding the stretch cache")),
            "{:?}",
            errors
        );
        run(
            &mut p,
            &mut h,
            Command::ClearLauncherSlot {
                slot: LauncherSlot {
                    track: slots,
                    scene: 1023,
                },
            },
        );
        *published.lock().unwrap() = Arc::new(p.snapshot());
        rig.session.edited();
        settle(&mut rig, 4);
        assert!(reported.lock().unwrap().is_empty());
        rig.session.seek(2700).unwrap();
        rig.session.play().unwrap();
        for _ in 0..6 {
            rig.sim.render(256).unwrap();
        }
        let output = rig.sim.render(256).unwrap();
        assert!(output.iter().all(|v| (*v - 0.125).abs() < 0.0001));
    }
}
