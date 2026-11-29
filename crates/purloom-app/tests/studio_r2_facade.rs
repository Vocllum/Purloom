mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lifecycle_support::Temp;
use purloom_app::studio::{
    AskTarget, BrowserId, ClipCopyMode, ClipPoolKind, CueRouting, PlaybackFactory, PreviewState,
    PreviewVolumeAction, Request, SendSpec, SendTap, Services, ShareMode, Studio, StudioEvent,
    SuggestionError, SuggestionId, SuggestionProposal, TrackKind,
};
use purloom_app::{
    Applied, ExportRequest, LaunchTiming, LauncherAction, LauncherState, MidiRouting,
    PlaybackClock, PlaybackPort, PlaybackState, PlaybackStatus, PreviewOutput, PreviewPhase,
};
use purloom_audio_io::{encode_wav, Dither, OutputFormat, Pcm};
use purloom_core::{
    ChangeSet, ClipId, Command, ContainerId, DeviceId, LauncherSlot, LoopRange, ModuleKind,
    Project, Suite, SuiteInit, Tick, TrackId, SUITE_KIND,
};
use purloom_engine::{ExportRange, ExportRate, PreviewStream, MAX_PLAN_BYTES};
use purloom_ui::views::ControlPhase;
use studio_e2e_support::device::{factory, Devices, MS};
use studio_e2e_support::Session;

const RATE: u32 = 48_000;

fn write_tone(path: &Path, frames: usize, seed: u64) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut state = seed;
    let mut samples = Vec::with_capacity(frames);
    for i in 0..frames {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let phase = (i as f32 * 440.0 / RATE as f32) * std::f32::consts::TAU;
        let jitter = ((state >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.01;
        samples.push((phase.sin() * 0.25 + jitter).clamp(-0.9, 0.9));
    }
    let wav = encode_wav(&samples, 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(path, wav).unwrap();
}

fn new_studio_session(name: &str) -> Session {
    let mut session = Session::new(name, RATE);
    let folder = session.path("project");
    assert_eq!(
        session.studio.request(Request::New { folder }),
        Applied::default()
    );
    session.idle();
    session.events();
    session
}

fn import_wav_into(session: &mut Session, filename: &str, frames: usize, seed: u64) -> ClipId {
    let incoming = session.path("incoming").join(filename);
    write_tone(&incoming, frames, seed);
    assert_eq!(
        session.studio.request(Request::Import {
            files: vec![incoming],
        }),
        Applied::default()
    );
    session.idle();
    session.events();
    *session
        .studio
        .project()
        .clips()
        .keys()
        .next_back()
        .expect("imported clip should exist")
}

struct GainSpyPort {
    inner: Box<dyn PlaybackPort>,
    gains: Rc<RefCell<Vec<f32>>>,
}

impl PlaybackPort for GainSpyPort {
    fn play_from(&mut self, tick: Tick) {
        self.inner.play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.inner.stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.inner.seek(tick);
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.inner.set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.inner.project_changed(project, changes);
    }

    fn poll(&mut self) {
        self.inner.poll();
    }

    fn status(&mut self) -> PlaybackStatus {
        self.inner.status()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.inner.take_peaks()
    }

    fn recording_clock(&self) -> Option<PlaybackClock> {
        self.inner.recording_clock()
    }

    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        self.inner.track_peaks()
    }

    fn launcher(&mut self, action: LauncherAction, timing: LaunchTiming) -> Result<(), String> {
        self.inner.launcher(action, timing)
    }

    fn launch_from(&mut self, action: LauncherAction, tick: Tick) -> Result<(), String> {
        self.inner.launch_from(action, tick)
    }

    fn launcher_state(&self, track: TrackId) -> LauncherState {
        self.inner.launcher_state(track)
    }

    fn restart(&mut self) {
        self.inner.restart();
    }

    fn restart_pending(&self) -> bool {
        self.inner.restart_pending()
    }

    fn arm_midi(&mut self, track: Option<TrackId>) {
        self.inner.arm_midi(track);
    }

    fn midi_routing(&self) -> MidiRouting {
        self.inner.midi_routing()
    }

    fn preview_output(&mut self) -> Result<PreviewOutput, String> {
        self.inner.preview_output()
    }

    fn preview_start(
        &mut self,
        request: u64,
        output: PreviewOutput,
        pcm: Arc<Pcm>,
    ) -> Result<(), String> {
        self.inner.preview_start(request, output, pcm)
    }

    fn preview_start_stream(
        &mut self,
        request: u64,
        output: PreviewOutput,
        stream: PreviewStream,
    ) -> Result<(), String> {
        self.inner.preview_start_stream(request, output, stream)
    }

    fn preview_stop(&mut self, request: u64) {
        self.inner.preview_stop(request);
    }

    fn preview_phase(&mut self, request: u64) -> PreviewPhase {
        self.inner.preview_phase(request)
    }

    fn preview_ran_dry(&self, request: u64) -> bool {
        self.inner.preview_ran_dry(request)
    }

    fn set_preview_gain(&mut self, linear: f32) {
        self.gains.borrow_mut().push(linear);
        self.inner.set_preview_gain(linear);
    }

    fn preview_played_frames(&self, request: u64, output: PreviewOutput) -> Option<u64> {
        self.inner.preview_played_frames(request, output)
    }
}

fn gain_spy_factory(devices: &Devices, gains: Rc<RefCell<Vec<f32>>>) -> PlaybackFactory {
    let mut inner_factory = factory(RATE, devices);
    Box::new(move |folder: &Path, project: &Project| {
        let inner = inner_factory(folder, project);
        Box::new(GainSpyPort {
            inner,
            gains: Rc::clone(&gains),
        })
    })
}

fn run_export_bytes(studio: &mut Studio, out_path: &Path) -> Vec<u8> {
    let request = ExportRequest {
        output: out_path.to_path_buf(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Pcm16,
        dither: None,
        range: ExportRange::Arrangement,
    };
    let applied = studio.start_export(request);
    assert!(applied.message.is_none(), "{applied:?}");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        studio.poll(0.01);
        for event in studio.take_events() {
            match event {
                StudioEvent::ExportFinished(_) => return fs::read(out_path).unwrap(),
                StudioEvent::ExportFailed(lines) => panic!("export failed: {lines:?}"),
                StudioEvent::ExportCancelled => panic!("export cancelled unexpectedly"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline, "export timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn revision_is_strictly_monotonic_across_edits_replace_and_close() {
    let temp = Temp::new("rev-monotonic");
    let mut studio = Studio::empty(Services::headless());
    assert_eq!(studio.revision(), 0);

    // Closed project commands are refused and must not bump revision.
    let refused = studio.commit(Command::AddTrack {
        name: "Ignored".to_owned(),
    });
    assert!(!refused.changed);
    assert_eq!(studio.revision(), 0);

    // Creating a new project via Studio::replace increments revision (from 0 -> 1).
    let folder_a = temp.join("proj-a");
    studio.request(Request::New {
        folder: folder_a.clone(),
    });
    while studio.jobs().opening {
        studio.poll(0.01);
    }
    assert!(studio.is_open());
    assert_eq!(studio.edits(), 0);
    let rev_after_new = studio.revision();
    assert_eq!(rev_after_new, 1);

    // Non-document actions never bump revision.
    studio.set_play_start(960.0);
    assert!(studio.adjust_preview_volume(PreviewVolumeAction::StepDb(-3.0)));
    assert_eq!(studio.revision(), rev_after_new);

    // Document commits, undo, redo each bump revision by 1.
    let applied = studio.commit(Command::AddTrack {
        name: "Bass".to_owned(),
    });
    assert!(applied.changed);
    assert_eq!(studio.revision(), rev_after_new + 1);
    let track_id = studio.project().tracks().last().unwrap().id;

    // No-op MakeClipUnique on non-linked? Actually missing clip fails -> no revision bump.
    let failed = studio.make_clip_unique(ClipId(999_999));
    assert!(!failed.changed);
    assert_eq!(studio.revision(), rev_after_new + 1);

    assert!(studio.undo().changed);
    assert_eq!(studio.revision(), rev_after_new + 2);
    assert!(studio.redo().changed);
    assert_eq!(studio.revision(), rev_after_new + 3);

    // Add a builtin gain device and drive edit_device_param Begin/Update/End.
    let rev_before_device = studio.revision();
    let add_dev = studio.commit(Command::AddDevice {
        track: track_id,
        position: 0,
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: Default::default(),
    });
    assert!(add_dev.changed);
    assert_eq!(studio.revision(), rev_before_device + 1);
    let dev_id = studio.project().tracks().last().unwrap().devices[0].id;
    let addr = purloom_core::Addr {
        device: dev_id,
        key: purloom_core::ParamKey::new("gain_db").unwrap(),
    };
    let rev_before_param = studio.revision();
    let p_begin = studio.edit_device_param(addr.clone(), ControlPhase::Begin, 0.5);
    assert!(!p_begin.changed);
    assert_eq!(studio.revision(), rev_before_param);
    let p_update = studio.edit_device_param(addr.clone(), ControlPhase::Update, 0.25);
    assert!(p_update.changed);
    assert_eq!(studio.revision(), rev_before_param + 1);
    let p_end = studio.edit_device_param(addr, ControlPhase::End, 0.25);
    assert!(!p_end.changed);
    assert_eq!(studio.revision(), rev_before_param + 1);

    // Save project A, then create project B: edits() resets to 0, revision() MUST NOT reset!
    let rev_before_replace = studio.revision();
    studio.request(Request::Save);
    while studio.jobs().saving {
        studio.poll(0.01);
    }
    let folder_b = temp.join("proj-b");
    studio.request(Request::New { folder: folder_b });
    while studio.jobs().opening {
        studio.poll(0.01);
    }
    assert_eq!(studio.edits(), 0);
    assert_eq!(studio.revision(), rev_before_replace + 1);

    // Re-open project A: revision keeps increasing monotonically.
    let rev_before_open = studio.revision();
    studio.request(Request::Open { folder: folder_a });
    while studio.jobs().opening {
        studio.poll(0.01);
    }
    assert_eq!(studio.edits(), 0);
    assert_eq!(studio.revision(), rev_before_open + 1);

    // Closing the project via Act::Exit also advances revision.
    let rev_before_close = studio.revision();
    studio.request(Request::Close);
    assert!(!studio.is_open());
    assert_eq!(studio.revision(), rev_before_close + 1);
}

#[test]
fn suggestion_lifecycle_audition_non_mutating_stale_rejection_and_atomic_history_commit() {
    // Closed studio rejects suggestion operations cleanly.
    let mut empty = Studio::empty(Services::headless());
    let dummy = SuggestionProposal {
        id: SuggestionId(1),
        author: "copilot".to_owned(),
        base_revision: 0,
        target: AskTarget::Project,
        summary: "Add track".to_owned(),
        commands: vec![Command::AddTrack {
            name: "Pad".to_owned(),
        }],
    };
    assert_eq!(
        empty.validate_suggestion(&dummy),
        Err(SuggestionError::NoProject)
    );
    assert_eq!(
        empty.audition_suggestion(&dummy),
        Err(SuggestionError::NoProject)
    );
    assert_eq!(
        empty.accept_suggestion(&dummy),
        Err(SuggestionError::NoProject)
    );

    let mut session = new_studio_session("suggestion-lifecycle");
    let clip_id = import_wav_into(&mut session, "loop.wav", 4_800, 7);
    let track_id = session.studio.project().tracks()[0].id;

    // Empty commands rejected.
    let empty_cmd = SuggestionProposal {
        id: SuggestionId(2),
        author: "assistant".to_owned(),
        base_revision: session.studio.revision(),
        target: AskTarget::Track(track_id),
        summary: "Nothing".to_owned(),
        commands: Vec::new(),
    };
    assert_eq!(
        session.studio.validate_suggestion(&empty_cmd),
        Err(SuggestionError::EmptyCommands)
    );

    // Start an asset preview so we can verify audition_suggestion isolates/stops it.
    let asset_id = *session.studio.project().assets().keys().next().unwrap();
    session.studio.preview_asset(asset_id);
    assert!(session.studio.preview().is_some());

    // Build a multi-command proposal targeting Track(track_id).
    let base_rev = session.studio.revision();
    let undo_before = session.studio.history().undo_len();
    let edits_before = session.studio.edits();
    let project_before = session.studio.project().snapshot();

    let proposal = SuggestionProposal {
        id: SuggestionId(42),
        author: "arrangement-advisor".to_owned(),
        base_revision: base_rev,
        target: AskTarget::Track(track_id),
        summary: "Rename track and duplicate clip".to_owned(),
        commands: vec![
            Command::RenameTrack {
                id: track_id,
                name: "Suggested Lead".to_owned(),
            },
            Command::DuplicateAudioClip {
                id: clip_id,
                track: track_id,
                start: Tick(1_920),
            },
        ],
    };

    // Audition must isolate preview, keep project/history/edits/revision untouched.
    let audition = session.studio.audition_suggestion(&proposal).unwrap();
    assert!(audition.preview_isolated);
    assert_eq!(audition.id, SuggestionId(42));
    assert!(session.studio.preview().is_none());
    assert_eq!(session.studio.suggestion_audition(), Some(audition));
    assert_eq!(session.studio.project(), &project_before);
    assert_eq!(session.studio.history().undo_len(), undo_before);
    assert_eq!(session.studio.edits(), edits_before);
    assert_eq!(session.studio.revision(), base_rev);

    // Failing batch (step 1 valid, step 2 missing track) must NOT mutate project or history or clear audition.
    let broken = SuggestionProposal {
        id: SuggestionId(43),
        author: "advisor".to_owned(),
        base_revision: base_rev,
        target: AskTarget::Track(track_id),
        summary: "Partial failure".to_owned(),
        commands: vec![
            Command::AddTrack {
                name: "Transient".to_owned(),
            },
            Command::RenameTrack {
                id: TrackId(888_888),
                name: "Nope".to_owned(),
            },
        ],
    };
    let err = session.studio.accept_suggestion(&broken).unwrap_err();
    assert!(matches!(err, SuggestionError::Rejected(_)), "{err:?}");
    assert_eq!(session.studio.project(), &project_before);
    assert_eq!(session.studio.history().undo_len(), undo_before);
    assert_eq!(session.studio.revision(), base_rev);
    assert!(session.studio.suggestion_audition().is_some());

    // Accept the valid proposal: 1 History entry, revision +1, audition cleared.
    let accepted = session.studio.accept_suggestion(&proposal).unwrap();
    assert!(accepted.changed);
    assert_eq!(session.studio.suggestion_audition(), None);
    assert_eq!(session.studio.history().undo_len(), undo_before + 1);
    assert_eq!(session.studio.edits(), edits_before + 1);
    assert_eq!(session.studio.revision(), base_rev + 1);
    assert_eq!(
        session.studio.project().track(track_id).unwrap().name,
        "Suggested Lead"
    );
    assert_eq!(session.studio.project().clips().len(), 2);

    // 1-step undo reverts the entire batch (domain state restored, IDs monotonically unrecycled);
    // 1-step redo re-applies it.
    assert!(session.studio.undo().changed);
    assert_eq!(
        session.studio.project().track(track_id).unwrap().name,
        project_before.track(track_id).unwrap().name
    );
    assert_eq!(session.studio.project().clips().len(), 1);
    assert_eq!(session.studio.project().clips(), project_before.clips());
    assert!(session.studio.redo().changed);
    assert_eq!(session.studio.project().clips().len(), 2);
    assert_eq!(
        session.studio.project().track(track_id).unwrap().name,
        "Suggested Lead"
    );

    // Re-submitting with stale base_revision fails with StaleRevision and zero state change.
    let stale_rev_err = session.studio.accept_suggestion(&proposal).unwrap_err();
    assert_eq!(
        stale_rev_err,
        SuggestionError::StaleRevision {
            expected: base_rev,
            current: session.studio.revision(),
        }
    );

    // Target staleness: create and delete a track, then check StaleTarget at current revision.
    session.studio.commit(Command::AddTrack {
        name: "Temp".to_owned(),
    });
    let temp_track = session.studio.project().tracks().last().unwrap().id;
    session.studio.remove_tracks(&[temp_track]);
    let stale_target = SuggestionProposal {
        id: SuggestionId(44),
        author: "advisor".to_owned(),
        base_revision: session.studio.revision(),
        target: AskTarget::Track(temp_track),
        summary: "Rename deleted track".to_owned(),
        commands: vec![Command::RenameTrack {
            id: temp_track,
            name: "Ghost".to_owned(),
        }],
    };
    assert_eq!(
        session.studio.validate_suggestion(&stale_target),
        Err(SuggestionError::StaleTarget(AskTarget::Track(temp_track)))
    );

    // Audition auto-clears on edit and on close.
    let valid_at_head = SuggestionProposal {
        id: SuggestionId(45),
        author: "advisor".to_owned(),
        base_revision: session.studio.revision(),
        target: AskTarget::Clip(clip_id),
        summary: "Move clip".to_owned(),
        commands: vec![Command::MoveClip {
            id: clip_id,
            track: track_id,
            start: Tick(480),
        }],
    };
    session.studio.audition_suggestion(&valid_at_head).unwrap();
    assert!(session.studio.suggestion_audition().is_some());
    assert!(
        session
            .studio
            .commit(Command::AddTrack {
                name: "Interrupt".to_owned(),
            })
            .changed
    );
    assert_eq!(session.studio.suggestion_audition(), None);

    let after_interrupt = SuggestionProposal {
        base_revision: session.studio.revision(),
        ..valid_at_head
    };
    session
        .studio
        .audition_suggestion(&after_interrupt)
        .unwrap();
    assert!(session.studio.suggestion_audition().is_some());
    session.studio.request(Request::Close);
    assert!(session.studio.question().is_some());
    assert_eq!(
        session.studio.validate_suggestion(&after_interrupt),
        Err(SuggestionError::Busy)
    );
    session
        .studio
        .answer(purloom_app::lifecycle::Choice::Discard);
    assert!(!session.studio.is_open());
    assert_eq!(session.studio.suggestion_audition(), None);
}

#[test]
fn clip_pool_container_and_take_lane_facades_roundtrip_and_guard_closed_studio() {
    let empty = Studio::empty(Services::headless());
    assert_eq!(empty.clip_share_mode(ClipId(1)), ShareMode::Independent);
    assert!(empty.clip_pools().is_empty());
    assert!(empty
        .clip_pool_members(purloom_app::studio::ClipPoolId(1))
        .is_empty());
    assert!(empty.containers().is_empty());
    assert!(empty.container(ContainerId(1)).is_none());
    assert!(empty.container_of_clip(ClipId(1)).is_none());
    assert!(empty.take_lanes(TrackId(1)).is_empty());

    let mut session = new_studio_session("clip-pool-facade");
    let clip_a = import_wav_into(&mut session, "part.wav", 4_800, 11);
    let track_id = session.studio.project().tracks()[0].id;

    let rev0 = session.studio.revision();
    let dup = session
        .studio
        .duplicate_clip_linked(clip_a, track_id, Tick(960));
    assert!(dup.changed);
    assert_eq!(session.studio.revision(), rev0 + 1);

    let pools = session.studio.clip_pools();
    assert_eq!(pools.len(), 1);
    assert_eq!(pools[0].kind, ClipPoolKind::Audio);
    assert_eq!(pools[0].members.len(), 2);
    let clip_b = pools[0]
        .members
        .iter()
        .copied()
        .find(|&id| id != clip_a)
        .unwrap();
    assert_eq!(
        session.studio.clip_share_mode(clip_a),
        ShareMode::Linked(pools[0].id)
    );
    assert_eq!(
        session.studio.clip_pool_members(pools[0].id),
        pools[0].members
    );

    // Copy to launcher linked, then make unique.
    let slot = LauncherSlot {
        track: track_id,
        scene: 0,
    };
    assert!(
        session
            .studio
            .copy_to_launcher_mode(clip_a, slot, ClipCopyMode::Link)
            .changed
    );
    let launcher_clip_id = session.studio.project().launcher_slots()[&slot].id();
    assert_eq!(
        session.studio.clip_share_mode(launcher_clip_id),
        ShareMode::Linked(pools[0].id)
    );
    assert!(session.studio.make_clip_unique(clip_b).changed);
    assert_eq!(
        session.studio.clip_share_mode(clip_b),
        ShareMode::Independent
    );
    assert!(session.studio.link_clips(clip_a, clip_b).changed);
    assert_eq!(
        session.studio.clip_share_mode(clip_b),
        ShareMode::Linked(pools[0].id)
    );

    // Container nest, move, resize, unpack.
    assert!(
        session
            .studio
            .nest_clips_to_container(track_id, vec![clip_a, clip_b])
            .changed
    );
    let cid = session.studio.container_of_clip(clip_a).unwrap();
    assert_eq!(session.studio.containers().len(), 1);
    assert!(session.studio.container(cid).is_some());
    assert!(
        session
            .studio
            .move_container(cid, track_id, Tick(480))
            .changed
    );
    assert!(session.studio.resize_container(cid, Tick(4_800)).changed);
    assert!(session.studio.unpack_container(cid).changed);
    assert!(session.studio.containers().is_empty());

    // Take lane add, comp region, remove.
    assert!(
        session
            .studio
            .add_take_lane(track_id, "Vocal Takes".to_owned())
            .changed
    );
    let lanes = session.studio.take_lanes(track_id);
    assert_eq!(lanes.len(), 1);
    let lane_id = lanes[0].id;
    assert!(
        session
            .studio
            .set_comp_region(lane_id, vec![(Tick(0), Tick(960), clip_a)])
            .changed
    );
    assert_eq!(
        session.studio.take_lanes(track_id)[0].active_ranges.len(),
        1
    );
    assert!(session.studio.remove_take_lane(lane_id).changed);
    assert!(session.studio.take_lanes(track_id).is_empty());

    // Undo restores the removed take lane.
    assert!(session.studio.undo().changed);
    assert_eq!(session.studio.take_lanes(track_id).len(), 1);
}

#[test]
fn track_groups_sends_and_topological_mix_order_facades() {
    let empty = Studio::empty(Services::headless());
    assert_eq!(empty.track_kind(TrackId(1)), None);
    assert_eq!(empty.track_parent_group(TrackId(1)), None);
    assert!(empty.child_tracks(TrackId(1)).is_empty());
    assert!(empty.track_sends(TrackId(1)).is_empty());
    assert!(empty.track_group_summary(TrackId(1)).is_none());
    assert!(empty.track_groups().is_empty());
    assert_eq!(
        empty.topological_mix_order().unwrap(),
        Vec::<TrackId>::new()
    );

    let mut session = new_studio_session("routing-facade");
    assert!(
        session
            .studio
            .commit(Command::AddTrack {
                name: "Drums".to_owned(),
            })
            .changed
    );
    let base_track = session.studio.project().tracks()[0].id;

    assert!(
        session
            .studio
            .add_track_with_kind("Drums Group".to_owned(), TrackKind::Group, None)
            .changed
    );
    let group_id = session.studio.project().tracks().last().unwrap().id;
    assert!(
        session
            .studio
            .add_track_with_kind("Reverb Return".to_owned(), TrackKind::Return, None)
            .changed
    );
    let return_id = session.studio.project().tracks().last().unwrap().id;
    assert!(
        session
            .studio
            .add_track_with_kind("Master".to_owned(), TrackKind::Master, None)
            .changed
    );
    let master_id = session.studio.project().tracks().last().unwrap().id;

    assert!(
        session
            .studio
            .set_track_parent(base_track, Some(group_id))
            .changed
    );
    assert!(
        session
            .studio
            .set_track_sends(
                base_track,
                vec![SendSpec {
                    target: return_id,
                    gain: 0.5,
                    tap: SendTap::PreFader,
                    enabled: true,
                }],
            )
            .changed
    );

    assert_eq!(session.studio.track_kind(group_id), Some(TrackKind::Group));
    assert_eq!(
        session.studio.track_parent_group(base_track),
        Some(group_id)
    );
    assert_eq!(session.studio.child_tracks(group_id), vec![base_track]);
    assert_eq!(session.studio.track_sends(base_track).len(), 1);

    let summary = session.studio.track_group_summary(base_track).unwrap();
    assert_eq!(summary.depth, 1);
    assert_eq!(summary.parent_group, Some(group_id));
    assert_eq!(session.studio.track_groups().len(), 4);

    let order = session.studio.topological_mix_order().unwrap();
    let pos = |id: TrackId| order.iter().position(|&t| t == id).unwrap();
    assert!(pos(base_track) < pos(group_id));
    assert!(pos(base_track) < pos(return_id));
    assert!(pos(group_id) < pos(master_id));
    assert!(pos(return_id) < pos(master_id));
}

#[test]
fn cue_bus_scales_preview_gain_and_isolates_master_meters_and_export() {
    let temp = Temp::new("cue-isolation");
    let devices = Devices::default();
    let gains = Rc::new(RefCell::new(Vec::new()));
    let mut services = Services::headless();
    services.playback = Some(gain_spy_factory(&devices, Rc::clone(&gains)));

    let mut studio = Studio::empty(services);
    let folder = temp.join("song");
    studio.request(Request::New { folder });
    while studio.jobs().opening {
        studio.poll(0.01);
    }
    let incoming = temp.join("incoming.wav");
    write_tone(&incoming, 9_600, 99);
    studio.request(Request::Import {
        files: vec![incoming],
    });
    while studio.jobs().importing > 0 {
        studio.poll(0.01);
    }
    studio.take_events();

    let track_id = studio.project().tracks()[0].id;
    let asset_id = *studio.project().assets().keys().next().unwrap();

    // Baseline export without preview or cue routing.
    let baseline_export = run_export_bytes(&mut studio, &temp.join("baseline.wav"));

    // Default CueRouting keeps effective_preview_gain == PreviewVolume::gain() (1.0).
    assert_eq!(studio.effective_preview_gain(), 1.0);
    assert!(!studio.is_track_cued(track_id));

    // Cue a track, attenuate cue gain to 0.5, and verify PreviewSender receives 0.5.
    gains.borrow_mut().clear();
    assert!(studio.set_cue_track(track_id, true).changed);
    assert!(studio.is_track_cued(track_id));
    assert!(studio.set_cue_gain(0.5).changed);
    assert!((studio.effective_preview_gain() - 0.5).abs() < 1e-6);
    assert!(
        gains
            .borrow()
            .last()
            .is_some_and(|&g| (g - 0.5).abs() < 1e-6),
        "expected published preview gain 0.5, got {:?}",
        *gains.borrow()
    );

    // Mute cue -> effective gain drops to 0.0 and publishes 0.0.
    assert!(studio.set_cue_mute(true).changed);
    assert_eq!(studio.effective_preview_gain(), 0.0);
    assert!(studio.cue_mix().mute);
    assert!((studio.cue_mix().gain - 0.5).abs() < 1e-6);
    assert_eq!(gains.borrow().last().copied(), Some(0.0));
    assert!(studio.set_cue_solo_exclusive(true).changed);
    assert!(studio.cue_routing().solo_exclusive);

    // Undo mute -> effective gain returns to 0.5 and publishes 0.5.
    assert!(studio.undo().changed);
    assert!(studio.undo().changed);
    assert!((studio.effective_preview_gain() - 0.5).abs() < 1e-6);
    assert!(gains
        .borrow()
        .last()
        .is_some_and(|&g| (g - 0.5).abs() < 1e-6));

    // Wait for audio session to settle to Running before starting preview.
    let device = devices.last().unwrap();
    device.advance(60 * MS);
    let mut now = 0.0;
    let audio_deadline = Instant::now() + Duration::from_secs(10);
    while !studio
        .audio()
        .is_some_and(|s| s.state == PlaybackState::Running && !s.compiling)
    {
        now += 0.125;
        studio.poll(now);
        assert!(
            Instant::now() < audio_deadline,
            "audio failed to enter Running"
        );
    }

    // Start preview_asset: renders isolated from Master peaks, History, and revision.
    let rev_before_preview = studio.revision();
    let undo_before_preview = studio.history().undo_len();
    studio.preview_asset(asset_id);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(studio.preview(), Some((_, PreviewState::Playing))) {
        now += 0.125;
        studio.poll(now);
        assert!(Instant::now() < deadline, "preview failed to enter Playing");
    }
    let state = studio.cue_bus_state();
    assert!(state.isolation.master_meters_isolated);
    assert!(state.isolation.offline_export_isolated);
    assert!(state.isolation.history_isolated);
    assert!(state.isolation.active_preview_request.is_some());
    assert!(state.active_preview.is_some());

    // Render audio callbacks while preview is playing; Master take_peaks remains silent (0.0)
    // because preview mixes post-Master-meter.
    let mixed = device.render(512);
    assert!(mixed.iter().any(|&s| s.abs() > 1e-4));
    now += 0.125;
    studio.poll(now);
    assert_eq!(studio.take_peaks(), [0.0, 0.0]);
    assert_eq!(studio.revision(), rev_before_preview);
    assert_eq!(studio.history().undo_len(), undo_before_preview);

    // Export while preview + cue routing are active must match baseline byte-for-byte.
    let active_cue_export = run_export_bytes(&mut studio, &temp.join("with_cue.wav"));
    assert_eq!(active_cue_export, baseline_export);

    // stop_all_cue_audition clears preview and any suggestion audition without touching project.
    let proposal = SuggestionProposal {
        id: SuggestionId(7),
        author: "advisor".to_owned(),
        base_revision: studio.revision(),
        target: AskTarget::Project,
        summary: "Add track".to_owned(),
        commands: vec![Command::AddTrack {
            name: "CueTest".to_owned(),
        }],
    };
    studio.audition_suggestion(&proposal).unwrap();
    assert!(studio.preview().is_none());
    assert!(studio.suggestion_audition().is_some());
    studio.stop_all_cue_audition();
    assert!(studio.suggestion_audition().is_none());
    assert!(studio.preview().is_none());
    let _ = CueRouting::default();
}

#[test]
fn graph_compile_summary_reports_costs_cycle_cuts_filters_not_loaded_and_catches_errors() {
    let empty = Studio::empty(Services::headless());
    assert!(empty.graph_compile_summary().is_err());

    let mut session = new_studio_session("graph-summary");
    let _clip = import_wav_into(&mut session, "audio.wav", 4_800, 33);
    let track_id = session.studio.project().tracks()[0].id;

    // Even with an audio clip and zero-budget AssetStore, NotLoaded is filtered out cleanly.
    let summary = session.studio.graph_compile_summary().unwrap();
    assert_eq!(summary.revision, session.studio.revision());
    assert_eq!(summary.budget_bytes, MAX_PLAN_BYTES);
    assert!(!summary.has_errors, "{:?}", summary.diagnostics);
    assert_eq!(summary.tracks.len(), 1);

    // Insert a factory synth suite onto the track -> uses_graph == true and cost_bytes > 0.
    let synth_id = session
        .studio
        .browser_entries("")
        .into_iter()
        .find(|entry| matches!(entry.id, BrowserId::FactorySuite { .. }))
        .expect("factory synth should exist")
        .id;
    assert!(
        session
            .studio
            .insert_browser_entry(&synth_id, track_id, Tick(0))
            .changed
    );

    let with_synth = session.studio.graph_compile_summary().unwrap();
    assert!(with_synth.total_cost_bytes > 0);
    assert!(with_synth.tracks[0].uses_graph);
    assert!(with_synth.tracks[0].cost_bytes > 0);

    // Insert a suite containing purloom.feedback_delay -> detected in cycle_cut_nodes.
    let suite_cmd = Command::AddSuiteDevice {
        track: track_id,
        position: 1,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: SuiteInit(Suite {
            name: "Feedback Rack".to_owned(),
            ..Suite::default()
        }),
    };
    assert!(session.studio.commit(suite_cmd).changed);
    let suite_device_id = session.studio.project().tracks()[0].devices[1].id;
    assert!(
        session
            .studio
            .insert_module_node(suite_device_id, "purloom.feedback_delay", 1)
            .changed
    );
    let feedback_node_id: DeviceId = session.studio.project().tracks()[0].devices[1]
        .inner
        .as_ref()
        .unwrap()
        .nodes[0]
        .id;

    let with_feedback = session.studio.graph_compile_summary().unwrap();
    assert!(with_feedback.cycle_cut_nodes.contains(&feedback_node_id));
    assert_eq!(
        with_feedback.total_pdc_latency_frames,
        with_feedback.engine_summary.total_latency_frames
    );
    assert_eq!(
        with_feedback.delay_plan.total_latency_frames,
        with_feedback.total_pdc_latency_frames
    );
    assert_eq!(
        with_feedback.tracks[0].total_path_latency_frames,
        with_feedback
            .engine_summary
            .buses
            .get(&track_id.0)
            .map_or(0, |bus| bus.total_path_latency_frames)
    );

    // Add an unknown module device -> graph_compile_summary reports has_errors == true.
    let bad_device = Command::AddDevice {
        track: track_id,
        position: 2,
        kind: ModuleKind::new("purloom.does_not_exist").unwrap(),
        module_version: 1,
        enabled: true,
        params: Default::default(),
    };
    assert!(session.studio.commit(bad_device).changed);
    let with_error = session.studio.graph_compile_summary().unwrap();
    assert!(with_error.has_errors);
    assert!(with_error.tracks[0].error_count > 0);
}
