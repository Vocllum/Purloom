use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    AutoWeaveSurface, CommitTiming, LoomStage, LoomStageError, MemberCommitAction, Services,
    ShareMode, Studio,
};
use purloom_core::{
    open_project, required_reader, save_atomic, ClipId, ClipPoolId, Command, DeviceId, ModuleKind,
    NewNote, ParamKey, Project, SurfaceWidgetKind, Tick, TrackId, PPQ,
    PRODUCTION_EXTENSIONS_READER_VERSION, SUITE_KIND,
};
use purloom_engine::factory_def;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r3-loom-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_synth_studio(folder: PathBuf) -> (Studio, TrackId, DeviceId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder,
        Services::headless(),
    );

    let track_applied = studio.commit(Command::AddTrack {
        name: "Lead".to_owned(),
    });
    assert!(track_applied.changed);
    let track_id = TrackId(track_applied.changes.created[0]);

    let synth_def = factory_def("purloom.basic-synth", 1)
        .expect("basic-synth factory template must exist")
        .expect("basic-synth factory template must parse");
    let dev_applied = studio.commit(Command::AddSuiteDevice {
        track: track_id,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: synth_def.suite_version,
        params: BTreeMap::new(),
        inner: synth_def.suite,
    });
    assert!(dev_applied.changed);
    let device_id = DeviceId(dev_applied.changes.created[0]);

    (studio, track_id, device_id)
}

fn create_three_linked_note_clips(
    studio: &mut Studio,
    track_id: TrackId,
) -> (ClipPoolId, [ClipId; 3]) {
    let c1_applied = studio.commit(Command::AddNoteClip {
        track: track_id,
        start: Tick(0),
        length: Tick(PPQ * 2),
    });
    assert!(c1_applied.changed);
    let clip_1 = ClipId(c1_applied.changes.created[0]);

    let seed_note = studio.commit(Command::AddNotes {
        clip: clip_1,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(PPQ),
            key: 60,
            velocity: 100,
        }],
    });
    assert!(seed_note.changed);

    let c2_applied = studio.duplicate_clip_linked(clip_1, track_id, Tick(PPQ * 2));
    assert!(c2_applied.changed);
    let clip_2 = *studio
        .project()
        .note_clips()
        .keys()
        .find(|&&id| id != clip_1)
        .expect("second linked clip must exist");

    let c3_applied = studio.duplicate_clip_linked(clip_1, track_id, Tick(PPQ * 4));
    assert!(c3_applied.changed);
    let clip_3 = *studio
        .project()
        .note_clips()
        .keys()
        .find(|&&id| id != clip_1 && id != clip_2)
        .expect("third linked clip must exist");

    let pool_id = match studio.clip_share_mode(clip_1) {
        ShareMode::Linked(id) => id,
        ShareMode::Independent => panic!("clip_1 must belong to a linked pool"),
    };
    assert_eq!(studio.clip_share_mode(clip_2), ShareMode::Linked(pool_id));
    assert_eq!(studio.clip_share_mode(clip_3), ShareMode::Linked(pool_id));

    (pool_id, [clip_1, clip_2, clip_3])
}

#[test]
fn pool_stage_branch_unique_audition_commit_and_single_undo() {
    let temp = TempDir::new("pool-stage");
    let (mut studio, track_id, _device_id) = open_synth_studio(temp.0.clone());
    let (pool_id, [clip_1, clip_2, clip_3]) = create_three_linked_note_clips(&mut studio, track_id);

    let pre_commit_snapshot = studio.project().snapshot();
    let base_rev = studio.revision();

    let mut session = studio
        .begin_pool_stage(pool_id)
        .expect("begin_pool_stage should succeed");
    assert_eq!(session.pool_id(), pool_id);
    assert_eq!(session.base_revision(), base_rev);
    assert_eq!(session.members().len(), 3);
    assert!(session
        .members()
        .iter()
        .all(|m| m.action == MemberCommitAction::SyncLinked));

    session
        .stage_command(Command::AddNotes {
            clip: clip_1,
            notes: vec![NewNote {
                start: Tick(0),
                length: Tick(PPQ),
                key: 67,
                velocity: 112,
            }],
        })
        .expect("staging AddNotes on scratch should succeed");

    session
        .set_member_action(clip_3, MemberCommitAction::BranchUnique)
        .expect("marking clip_3 BranchUnique should succeed");

    // Live project must remain completely untouched before commit.
    assert_eq!(studio.revision(), base_rev);
    assert_eq!(studio.project(), &pre_commit_snapshot);
    for clip_id in [clip_1, clip_2, clip_3] {
        assert_eq!(
            studio.project().note_clip(clip_id).unwrap().notes().len(),
            1
        );
    }

    // Diff preview should reflect 2 synced clips receiving the note and 1 branched clip.
    let diff = session.diff_summary(studio.project());
    assert_eq!(diff.pool_id, pool_id);
    assert_eq!(diff.sync_count, 2);
    assert_eq!(diff.branch_count, 1);
    assert_eq!(diff.branched_clips, vec![clip_3]);
    assert_eq!(diff.notes_added, 2);
    assert_eq!(diff.notes_removed, 0);
    assert!(!diff.is_stale(studio.revision()));
    assert!(diff.has_changes());

    // Deterministic A/B audition buffers must both be audible and differ.
    let audition_a = session.audition_pair(studio.project(), 0.4);
    let audition_b = session.audition_pair(studio.project(), 0.4);
    assert_eq!(
        audition_a, audition_b,
        "audition render must be deterministic"
    );
    assert!(audition_a.frames > 0);
    assert!(
        audition_a.rms_original > 0.0,
        "original render should be audible"
    );
    assert!(
        audition_a.rms_staged > 0.0,
        "staged render should be audible"
    );
    assert!(audition_a.differs(), "A/B audition buffers must differ");
    assert_ne!(audition_a.original, audition_a.staged);

    // Commit atomically as a single batch.
    let report = studio
        .commit_pool_stage(session)
        .expect("commit_pool_stage should succeed");
    assert_eq!(report.pool_id, pool_id);
    assert_eq!(report.base_revision, base_rev);
    assert_eq!(report.new_revision, base_rev + 1);
    assert_eq!(report.synced_clips.len(), 2);
    assert_eq!(report.branched_clips, vec![clip_3]);

    // Clips #1 and #2 stay linked and receive the new G4 note; clip #3 keeps only C4 and becomes unique.
    assert_eq!(studio.clip_share_mode(clip_1), ShareMode::Linked(pool_id));
    assert_eq!(studio.clip_share_mode(clip_2), ShareMode::Linked(pool_id));
    assert_eq!(studio.clip_share_mode(clip_3), ShareMode::Independent);

    let keys_of = |studio: &Studio, clip: ClipId| -> Vec<u8> {
        let mut keys: Vec<u8> = studio
            .project()
            .note_clip(clip)
            .unwrap()
            .notes()
            .iter()
            .map(|n| n.key)
            .collect();
        keys.sort_unstable();
        keys
    };
    assert_eq!(keys_of(&studio, clip_1), vec![60, 67]);
    assert_eq!(keys_of(&studio, clip_2), vec![60, 67]);
    assert_eq!(keys_of(&studio, clip_3), vec![60]);

    // ONE single undo restores all 3 clips back into the original linked pool with original notes.
    let undone = studio.undo();
    assert!(undone.changed);
    assert_eq!(studio.clip_share_mode(clip_1), ShareMode::Linked(pool_id));
    assert_eq!(studio.clip_share_mode(clip_2), ShareMode::Linked(pool_id));
    assert_eq!(studio.clip_share_mode(clip_3), ShareMode::Linked(pool_id));
    assert_eq!(studio.clip_pool_members(pool_id).len(), 3);
    assert_eq!(keys_of(&studio, clip_1), vec![60]);
    assert_eq!(keys_of(&studio, clip_2), vec![60]);
    assert_eq!(keys_of(&studio, clip_3), vec![60]);
}

#[test]
fn pool_stage_retargets_staged_edit_when_original_target_is_branched() {
    let temp = TempDir::new("pool-retarget");
    let (mut studio, track_id, _device_id) = open_synth_studio(temp.0.clone());
    let (pool_id, [clip_1, clip_2, clip_3]) = create_three_linked_note_clips(&mut studio, track_id);

    let mut session = studio.begin_pool_stage(pool_id).unwrap();
    // Stage edit targeting clip_3, then branch clip_3 out of the pool.
    session
        .stage_command(Command::AddNotes {
            clip: clip_3,
            notes: vec![NewNote {
                start: Tick(PPQ / 2),
                length: Tick(PPQ / 2),
                key: 72,
                velocity: 96,
            }],
        })
        .unwrap();
    session
        .set_member_action(clip_3, MemberCommitAction::BranchUnique)
        .unwrap();

    studio.commit_pool_stage(session).unwrap();

    assert_eq!(studio.clip_share_mode(clip_3), ShareMode::Independent);
    assert_eq!(studio.project().note_clip(clip_3).unwrap().notes().len(), 1);
    assert_eq!(studio.project().note_clip(clip_1).unwrap().notes().len(), 2);
    assert_eq!(studio.project().note_clip(clip_2).unwrap().notes().len(), 2);

    assert!(studio.undo().changed);
    assert_eq!(studio.clip_share_mode(clip_3), ShareMode::Linked(pool_id));
    assert_eq!(studio.project().note_clip(clip_1).unwrap().notes().len(), 1);
    assert_eq!(studio.project().note_clip(clip_2).unwrap().notes().len(), 1);
    assert_eq!(studio.project().note_clip(clip_3).unwrap().notes().len(), 1);
}

#[test]
fn stale_revision_fencing_rejects_pool_graph_and_proposal_commits() {
    let temp = TempDir::new("stale-fence");
    let (mut studio, track_id, device_id) = open_synth_studio(temp.0.clone());
    let (pool_id, [clip_1, _clip_2, _clip_3]) =
        create_three_linked_note_clips(&mut studio, track_id);

    let base_rev = studio.revision();

    let mut pool_session = studio.begin_pool_stage(pool_id).unwrap();
    pool_session
        .stage_command(Command::AddNotes {
            clip: clip_1,
            notes: vec![NewNote {
                start: Tick(PPQ / 2),
                length: Tick(PPQ / 2),
                key: 64,
                velocity: 90,
            }],
        })
        .unwrap();

    let mut graph_session = studio.begin_graph_stage(track_id, device_id).unwrap();
    graph_session.auto_weave_surface(4).unwrap();

    let proposal_session = studio
        .begin_proposal_stage(
            "Rename lead track",
            vec![Command::RenameTrack {
                id: track_id,
                name: "Lead Renamed".to_owned(),
            }],
        )
        .unwrap();

    // Mutate Studio externally while staging sessions are open.
    let external = studio.commit(Command::AddTrack {
        name: "External Track".to_owned(),
    });
    assert!(external.changed);
    let current_rev = studio.revision();
    assert_eq!(current_rev, base_rev + 1);
    let frozen_snapshot = studio.project().snapshot();

    assert!(pool_session.is_stale(current_rev));
    assert!(pool_session
        .diff_summary(studio.project())
        .is_stale(current_rev));
    assert!(graph_session.is_stale(current_rev));
    assert!(proposal_session.is_stale(current_rev));
    assert!(proposal_session.diff_summary().is_stale(current_rev));

    assert_eq!(
        studio.commit_pool_stage(pool_session),
        Err(LoomStageError::StaleRevision {
            expected: base_rev,
            current: current_rev,
        })
    );
    assert_eq!(
        studio.commit_graph_stage(graph_session, CommitTiming::Immediate),
        Err(LoomStageError::StaleRevision {
            expected: base_rev,
            current: current_rev,
        })
    );
    assert_eq!(
        studio.commit_proposal_stage(proposal_session),
        Err(LoomStageError::StaleRevision {
            expected: base_rev,
            current: current_rev,
        })
    );
    assert_eq!(
        studio
            .begin_proposal_stage_at(
                base_rev,
                "Stale start",
                vec![Command::RenameTrack {
                    id: track_id,
                    name: "Should Fail".to_owned(),
                }],
            )
            .unwrap_err(),
        LoomStageError::StaleRevision {
            expected: base_rev,
            current: current_rev,
        }
    );

    // Project and revision remain completely uncorrupted after all rejected commits.
    assert_eq!(studio.revision(), current_rev);
    assert_eq!(studio.project(), &frozen_snapshot);
}

#[test]
fn graph_stage_auto_weave_next_bar_v10_roundtrip_and_single_undo() {
    let temp = TempDir::new("graph-stage");
    let (mut studio, track_id, device_id) = open_synth_studio(temp.0.clone());

    let pre_commit_snapshot = studio.project().snapshot();
    let playing_rev = studio.revision();

    let mut session = studio
        .begin_graph_stage(track_id, device_id)
        .expect("begin_graph_stage should succeed");
    assert_eq!(session.playing_revision(), playing_rev);
    assert_eq!(session.track_id(), track_id);
    assert_eq!(session.device_id(), device_id);

    // Stage a parameter edit on the suite's first exposed param (or inner node).
    let (param_device, param_key) = {
        let dev = studio.project().device(device_id).unwrap();
        let suite = dev.inner.as_deref().expect("basic-synth is a suite");
        let first = suite
            .exposed
            .first()
            .expect("basic-synth should have exposed parameters");
        (first.node, first.target.clone())
    };
    session
        .stage_command(Command::SetDeviceParam {
            id: param_device,
            key: param_key.clone(),
            value: 0.72,
        })
        .expect("staging SetDeviceParam should succeed");

    // Auto-weave a 4-column SurfaceDef from the staged graph.
    let surface = session
        .auto_weave_surface(4)
        .expect("auto_weave_surface should synthesize a valid surface");
    assert!(surface.validate().is_ok());
    assert_eq!(surface.columns, 4);
    assert!(surface.rows >= 1);
    assert!(surface.controls.len() >= 2);
    assert!(
        surface
            .controls
            .iter()
            .any(|ctrl| ctrl.kind == SurfaceWidgetKind::Meter),
        "auto-woven surface should include an output meter"
    );
    assert!(
        surface
            .controls
            .iter()
            .any(|ctrl| ctrl.target_param.is_some()),
        "auto-woven surface should bind device parameters"
    );

    // Live project must stay untouched while editing in the graph stage.
    assert_eq!(studio.revision(), playing_rev);
    assert!(studio.project().device_surface(device_id).is_none());
    assert_eq!(studio.project(), &pre_commit_snapshot);

    // Verify exact NextBar quantization math across mid-bar and exact-bar ticks.
    let bar_ticks = PPQ * 4;
    assert_eq!(
        CommitTiming::NextBar {
            current_tick: Tick(0),
            bar_ticks,
        }
        .resolve_swap_tick(Tick::ZERO)
        .unwrap(),
        Tick(bar_ticks)
    );
    assert_eq!(
        CommitTiming::NextBar {
            current_tick: Tick(1200),
            bar_ticks,
        }
        .resolve_swap_tick(Tick::ZERO)
        .unwrap(),
        Tick(bar_ticks)
    );
    assert_eq!(
        CommitTiming::NextBar {
            current_tick: Tick(bar_ticks),
            bar_ticks,
        }
        .resolve_swap_tick(Tick::ZERO)
        .unwrap(),
        Tick(bar_ticks * 2)
    );

    // Commit with NextBar timing.
    let timing = CommitTiming::NextBar {
        current_tick: Tick(1200),
        bar_ticks,
    };
    let report = studio
        .commit_graph_stage(session, timing)
        .expect("commit_graph_stage should succeed");
    assert_eq!(report.track_id, track_id);
    assert_eq!(report.device_id, device_id);
    assert_eq!(report.playing_revision, playing_rev);
    assert_eq!(report.new_revision, playing_rev + 1);
    assert_eq!(report.swap_tick, Tick(bar_ticks));
    assert!(report.surface_applied);
    assert_eq!(report.command_count, 2);

    assert_eq!(studio.project().device_surface(device_id), Some(&surface));
    assert_eq!(
        studio
            .project()
            .device(param_device)
            .unwrap()
            .params
            .get(&param_key)
            .copied(),
        Some(0.72)
    );

    // Verify v10 project_file save/reload roundtrip preserves the synthesized SurfaceDef.
    assert_eq!(
        required_reader(studio.project()),
        PRODUCTION_EXTENSIONS_READER_VERSION
    );
    let project_file = temp.0.join("project.purloom");
    save_atomic(studio.project(), &project_file).expect("v10 project save should succeed");
    let reopened = open_project(&project_file).expect("v10 project reload should succeed");
    assert_eq!(reopened.project.device_surface(device_id), Some(&surface));
    assert_eq!(
        reopened
            .project
            .device(param_device)
            .unwrap()
            .params
            .get(&param_key)
            .copied(),
        Some(0.72)
    );

    // Single undo reverts both the param edit and the synthesized surface atomically.
    let undone = studio.undo();
    assert!(undone.changed);
    assert!(studio.project().device_surface(device_id).is_none());
    assert_eq!(
        studio
            .project()
            .device(param_device)
            .unwrap()
            .params
            .get(&param_key)
            .copied(),
        pre_commit_snapshot
            .device(param_device)
            .unwrap()
            .params
            .get(&param_key)
            .copied()
    );

    // Also verify AutoWeaveSurface works deterministically on a built-in leaf device.
    let leaf_applied = studio.commit(Command::AddDevice {
        track: track_id,
        position: 1,
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([(ParamKey::new("gain_db").unwrap(), 0.5)]),
    });
    assert!(leaf_applied.changed);
    let leaf_id = DeviceId(leaf_applied.changes.created[0]);
    let leaf_surface = AutoWeaveSurface::synthesize(studio.project(), leaf_id, 2).unwrap();
    assert!(leaf_surface.validate().is_ok());
    assert!(leaf_surface
        .controls
        .iter()
        .any(|c| c.target_param.as_ref().map(ParamKey::as_str) == Some("gain_db")));
}

#[test]
fn proposal_stage_diff_audition_discard_and_atomic_commit_undo() {
    let temp = TempDir::new("proposal-stage");
    let (mut studio, track_id, _device_id) = open_synth_studio(temp.0.clone());

    let clip_applied = studio.commit(Command::AddNoteClip {
        track: track_id,
        start: Tick(0),
        length: Tick(PPQ * 2),
    });
    let clip_id = ClipId(clip_applied.changes.created[0]);
    assert!(
        studio
            .commit(Command::AddNotes {
                clip: clip_id,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(PPQ),
                    key: 60,
                    velocity: 100,
                }],
            })
            .changed
    );

    let pre_snapshot = studio.project().snapshot();
    let base_rev = studio.revision();

    let proposed_commands = vec![
        Command::RenameTrack {
            id: track_id,
            name: "Lead Chord".to_owned(),
        },
        Command::AddNotes {
            clip: clip_id,
            notes: vec![
                NewNote {
                    start: Tick(0),
                    length: Tick(PPQ),
                    key: 64,
                    velocity: 104,
                },
                NewNote {
                    start: Tick(0),
                    length: Tick(PPQ),
                    key: 67,
                    velocity: 108,
                },
            ],
        },
    ];

    // Stage proposal, inspect diff + audition, then discard with zero side effects.
    let proposal = studio
        .begin_proposal_stage("Build C-major triad", proposed_commands.clone())
        .expect("begin_proposal_stage should succeed");
    assert_eq!(proposal.base_revision, base_rev);
    assert_eq!(proposal.label, "Build C-major triad");

    let diff = proposal.diff_summary();
    assert_eq!(diff.command_count, 2);
    assert_eq!(diff.tracks_touched, vec![track_id]);
    assert_eq!(diff.clips_touched, vec![clip_id]);
    assert_eq!(diff.notes_added, 2);
    assert_eq!(diff.notes_removed, 0);
    assert!(diff.has_changes);
    assert!(!diff.is_stale(studio.revision()));

    let audition = proposal.audition_pair(studio.project(), 0.4);
    assert!(audition.frames > 0);
    assert!(audition.rms_original > 0.0);
    assert!(audition.rms_staged > 0.0);
    assert!(audition.differs());

    // Wrap briefly in unified LoomStage handle to confirm shared inspection API.
    let stage = LoomStage::Proposal(Box::new(proposal));
    assert_eq!(stage.base_revision(), base_rev);
    assert!(!stage.is_stale(studio.revision()));
    if let LoomStage::Proposal(boxed) = stage {
        boxed.discard();
    }

    assert_eq!(studio.revision(), base_rev);
    assert_eq!(studio.project(), &pre_snapshot);

    // Re-stage and commit atomically, then undo in one step.
    let proposal = studio
        .begin_proposal_stage("Build C-major triad", proposed_commands)
        .unwrap();
    let report = studio
        .commit_proposal_stage(proposal)
        .expect("commit_proposal_stage should succeed");
    assert_eq!(report.base_revision, base_rev);
    assert_eq!(report.new_revision, base_rev + 1);
    assert_eq!(report.command_count, 2);
    assert_eq!(studio.project().track(track_id).unwrap().name, "Lead Chord");
    assert_eq!(
        studio.project().note_clip(clip_id).unwrap().notes().len(),
        3
    );

    let undone = studio.undo();
    assert!(undone.changed);
    assert_eq!(studio.project().track(track_id).unwrap().name, "Lead");
    assert_eq!(
        studio.project().note_clip(clip_id).unwrap().notes().len(),
        1
    );
}
