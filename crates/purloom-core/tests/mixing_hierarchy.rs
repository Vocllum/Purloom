mod common;
#[path = "common/open.rs"]
mod open;

use std::collections::BTreeSet;

use open::open_from_string;
use purloom_core::{
    required_reader, save_to_string, validate_project, Command, CueRouting, Error, History,
    InvariantViolation, Project, SendSpec, SendTap, TrackId, TrackKind,
};
use serde_json::{json, Value};

#[test]
fn track_hierarchy_sends_cue_routing_and_topological_mix_order() {
    let mut project = Project::new();
    let mut history = History::new();

    let master = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Master".into(),
                    kind: TrackKind::Master,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let reverb = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Reverb".into(),
                    kind: TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let drums = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Drums".into(),
                    kind: TrackKind::Group,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let kick = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Kick".into(),
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: Some(drums),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: kick,
                sends: vec![SendSpec {
                    target: reverb,
                    gain: 0.5,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetCueRouting {
                cue: CueRouting {
                    output_bus: Some(master),
                    gain: 0.75,
                    mute: false,
                    solo_exclusive: true,
                    cued_tracks: BTreeSet::from([kick]),
                },
            },
        )
        .unwrap();

    assert_eq!(required_reader(&project), 9);
    assert_eq!(
        project
            .child_tracks(drums)
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![kick]
    );
    let order = project.topological_mix_order().unwrap();
    let pos = |id: TrackId| order.iter().position(|&x| x == id).unwrap();
    assert!(pos(kick) < pos(drums));
    assert!(pos(kick) < pos(reverb));
    assert!(pos(drums) < pos(master));
    assert!(pos(reverb) < pos(master));

    // In-use track guards
    assert!(matches!(
        history.do_(&mut project, Command::RemoveTrack { id: drums }),
        Err(Error::TrackInUse(id)) if id == drums
    ));
    assert!(matches!(
        history.do_(&mut project, Command::RemoveTrack { id: reverb }),
        Err(Error::TrackInUse(id)) if id == reverb
    ));
    assert!(matches!(
        history.do_(&mut project, Command::RemoveTrack { id: master }),
        Err(Error::TrackInUse(id)) if id == master
    ));

    // Cannot add a second Master
    assert!(matches!(
        history.do_(
            &mut project,
            Command::AddTrackWithKind {
                name: "Master2".into(),
                kind: TrackKind::Master,
                parent_group: None,
            }
        ),
        Err(Error::InvariantViolation(
            InvariantViolation::MasterTrackCount
        ))
    ));

    // Cannot send to Master, Group, or AudioOrInstrument
    for bad_target in [master, drums, kick] {
        assert!(history
            .do_(
                &mut project,
                Command::SetTrackSends {
                    id: drums,
                    sends: vec![SendSpec {
                        target: bad_target,
                        gain: 0.5,
                        tap: SendTap::PreFader,
                        enabled: true,
                    }],
                }
            )
            .is_err());
    }

    // Cannot form group cycle
    let outer = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Outer".into(),
                    kind: TrackKind::Group,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTrackParent {
                id: drums,
                parent: Some(outer),
            },
        )
        .unwrap();
    assert!(matches!(
        history.do_(
            &mut project,
            Command::SetTrackParent {
                id: outer,
                parent: Some(drums),
            }
        ),
        Err(Error::InvariantViolation(
            InvariantViolation::TrackGroupCycle
        ))
    ));

    // Cannot form return-to-return send cycle
    let delay_ret = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Delay".into(),
                    kind: TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: reverb,
                sends: vec![SendSpec {
                    target: delay_ret,
                    gain: 0.25,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    assert!(matches!(
        history.do_(
            &mut project,
            Command::SetTrackSends {
                id: delay_ret,
                sends: vec![SendSpec {
                    target: reverb,
                    gain: 0.25,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            }
        ),
        Err(Error::InvariantViolation(
            InvariantViolation::TrackRoutingCycle
        ))
    ));

    // Persistence & independent v9 without any v8 fields!
    validate_project(&project).unwrap();
    assert!(project.clip_pools().is_empty());
    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);

    let mut bad_reader: Value = serde_json::from_str(&saved).unwrap();
    bad_reader["min_reader"] = json!(8);
    assert!(matches!(
        open_from_string(&bad_reader.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));

    // Undo / redo roundtrip
    while history.undo(&mut project).unwrap() {}
    assert!(project.tracks().is_empty());
    while history.redo(&mut project).unwrap() {}
    assert_eq!(save_to_string(&project), saved);
}
