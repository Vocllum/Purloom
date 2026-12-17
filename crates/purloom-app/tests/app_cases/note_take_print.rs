use super::*;
use purloom_core::{
    Addr, ExprBreakpoint, LaneId, LanePoint, NoteExpression, Shape, Target, Tempo, TempoMap,
};

fn choose(
    studio: &mut Studio,
    track: TrackId,
    source: Option<ClipId>,
    active_ranges: Vec<(Tick, Tick, ClipId)>,
) {
    let lane = LaneId(studio.add_take_lane(track, "Take".into()).changes.created[0]);
    if let Some(id) = source {
        assert!(
            studio
                .commit(Command::SetTakeLaneSourceClip {
                    id: lane,
                    source_clip: Some(id)
                })
                .changed
        );
    }
    if !active_ranges.is_empty() {
        assert!(studio.set_comp_region(lane, active_ranges).changed);
    }
}

fn assert_undo(studio: &mut Studio, before: &str) {
    let mut expected: serde_json::Value = serde_json::from_str(before).unwrap();
    let next = studio.project().next_id();
    assert!(next > expected["next_id"].as_u64().unwrap());
    expected["next_id"] = next.into();
    assert!(studio.undo().changed);
    let after: serde_json::Value =
        serde_json::from_str(&purloom_core::save_to_string(studio.project())).unwrap();
    assert_eq!(after, expected);
}

fn render_track(studio: &mut Studio, track: TrackId, freeze: bool) -> ClipId {
    if freeze {
        studio
            .freeze_track(track, FreezeOptions::default())
            .unwrap();
        studio.frozen_track_record(track).unwrap().frozen_clip_id
    } else {
        let result = studio.bounce_selection_or_track(track, &[], None);
        assert!(result.changed, "{:?}", result.message);
        studio
            .project()
            .clips()
            .values()
            .find(|c| c.track != track)
            .unwrap()
            .id
    }
}

fn check_render(
    studio: &mut Studio,
    temp: &TempDir,
    track: TrackId,
    freeze: bool,
    start: Tick,
    end: Tick,
) {
    let before = purloom_core::save_to_string(studio.project());
    let view = studio.project().tempo_map().at_rate(48000).unwrap();
    let first = view.frame_at(start) as usize;
    let stop = view.frame_at(end) as usize + 96000;
    let expected = render_project_span(studio.project(), &temp.0, 48000, 0, stop as u64);
    assert!(expected[..first * 2].iter().all(|x| *x == 0.));
    assert!(rms(&expected[first * 2..]) > 0.00001);
    let id = render_track(studio, track, freeze);
    let clip = &studio.project().clips()[&id];
    let asset = &studio.project().assets()[&clip.asset];
    let (_, _, _, actual) = read_wav_f32(&temp.0.join(&asset.rel_path));
    let mut print = studio.project().snapshot();
    if !freeze {
        print
            .apply(Command::SetTrackMix {
                id: track,
                mix: purloom_core::TrackMix {
                    mute: true,
                    ..Default::default()
                },
            })
            .unwrap();
    }
    let replay = render_project_span(&print, &temp.0, 48000, 0, stop as u64);
    let peak = max_abs_diff(&expected, &replay);
    assert_eq!(peak, 0., "playing the printed track changed the attack");
    assert_eq!(
        (view.frame_at(clip.start) as usize, actual.len() / 2),
        (first, stop - first),
        "note take render included an unused range"
    );
    let reference = &expected[first * 2..];
    assert_eq!(
        max_abs_diff(reference, &actual),
        0.,
        "print differs from playback at {:?}",
        reference.iter().zip(&actual).position(|(x, y)| x != y)
    );
    if freeze {
        save_atomic(studio.project(), &temp.0.join("project.purloom")).unwrap();
        let mut reopened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
        assert!(reopened.is_track_frozen(track));
        let reopened_mix = render_project_span(reopened.project(), &temp.0, 48000, 0, stop as u64);
        assert_eq!(max_abs_diff(&expected, &reopened_mix), 0.);
        reopened.unfreeze_track(track).unwrap();
        let restored = render_project_span(reopened.project(), &temp.0, 48000, 0, stop as u64);
        assert_eq!(max_abs_diff(&expected, &restored), 0.);
    }
    assert_undo(studio, &before);
}

fn lead_with_spare(freeze: bool) {
    let temp = TempDir::new("midi-take-active-extent");
    let (mut studio, track, _, _, lead) = build_instrument_studio(temp.0.clone());
    let spare = studio
        .create_note_clip(track, Tick(8 * PPQ), Tick(4 * PPQ))
        .unwrap();
    let note = studio.commit(Command::AddNotes {
        clip: spare,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(2 * PPQ),
            key: 51,
            velocity: 116,
        }],
    });
    assert!(note.changed);
    choose(
        &mut studio,
        track,
        Some(lead),
        vec![(Tick(480), Tick(1200), lead)],
    );
    choose(&mut studio, track, Some(spare), vec![]);
    check_render(&mut studio, &temp, track, freeze, Tick(472), Tick(1200));
}

#[test]
fn whole_track_bounce_omits_a_dormant_note_take() {
    lead_with_spare(false);
}

#[test]
fn freeze_omits_a_dormant_note_take() {
    lead_with_spare(true);
}

#[test]
fn silent_note_take_intervals_do_not_create_files() {
    for active in [false, true] {
        let temp = TempDir::new("midi-take-empty");
        let (mut studio, track, _, _, lead) = build_instrument_studio(temp.0.clone());
        if active {
            let last = studio
                .project()
                .note_clip(lead)
                .unwrap()
                .notes()
                .last()
                .unwrap()
                .id;
            assert!(
                studio
                    .commit(Command::RemoveNotes {
                        clip: lead,
                        ids: vec![last]
                    })
                    .changed
            );
            choose(
                &mut studio,
                track,
                None,
                vec![(Tick(3 * PPQ), Tick(5 * PPQ), lead)],
            );
        } else {
            choose(&mut studio, track, Some(lead), vec![]);
        }
        let before = purloom_core::save_to_string(studio.project());
        assert!(
            matches!(studio.freeze_track(track,FreezeOptions::default()),Err(FreezeError::EmptyTrack(id)) if id==track)
        );
        assert!(!studio.bounce_selection_or_track(track, &[], None).changed);
        assert_eq!(purloom_core::save_to_string(studio.project()), before);
        assert!(!temp.0.join("media").exists());
    }
}

fn shaped_fixture(temp: &TempDir) -> (Studio, TrackId) {
    let (mut studio, track, _, gain, lead) = build_instrument_studio(temp.0.clone());
    let id = studio.project().note_clip(lead).unwrap().notes()[1].id;
    assert!(
        studio
            .commit(Command::SetNoteExpression {
                note: id,
                expression: Some(NoteExpression {
                    pitch_envelope: vec![ExprBreakpoint::new(Tick(480), 700.)],
                    ..NoteExpression::default()
                })
            })
            .changed
    );
    let target = Target::Param(Addr {
        device: gain,
        key: ParamKey::new("gain_db").unwrap(),
    });
    assert!(
        studio
            .commit(Command::AddLane {
                target,
                points: vec![
                    LanePoint {
                        tick: Tick(PPQ),
                        value: 102. / 144.,
                        shape: Shape::Linear
                    },
                    LanePoint {
                        tick: Tick(PPQ + 1),
                        value: 120. / 144.,
                        shape: Shape::Hold
                    },
                ]
            })
            .changed
    );
    choose(
        &mut studio,
        track,
        None,
        vec![(Tick(PPQ), Tick(PPQ + 180), lead)],
    );
    choose(
        &mut studio,
        track,
        None,
        vec![(Tick(PPQ + 90), Tick(PPQ + 240), lead)],
    );
    (studio, track)
}

#[test]
fn freeze_warms_up_the_pick_but_keeps_only_its_attack_guard() {
    let temp = TempDir::new("midi-freeze-automation");
    let (mut studio, track) = shaped_fixture(&temp);
    check_render(
        &mut studio,
        &temp,
        track,
        true,
        Tick(PPQ - 8),
        Tick(PPQ + 240),
    );
}

#[test]
fn bounce_keeps_overlapping_note_windows_and_their_untrimmed_expression() {
    let temp = TempDir::new("midi-bounce-automation");
    let (mut studio, track) = shaped_fixture(&temp);
    check_render(
        &mut studio,
        &temp,
        track,
        false,
        Tick(PPQ - 8),
        Tick(PPQ + 240),
    );
}

#[test]
fn one_tick_pick_at_low_rate_keeps_the_gate_sample() {
    let temp = TempDir::new("midi-take-one-frame");
    let (mut studio, track, _, _, lead) = build_instrument_studio(temp.0.clone());
    let tempo_map = TempoMap::constant(Tempo::from_bpm(999).unwrap());
    let view = tempo_map.at_rate(8000).unwrap();
    let on = (1..20)
        .find(|&t| view.frame_at(Tick(t)) == view.frame_at(Tick(t + 1)))
        .unwrap();
    assert!(studio.commit(Command::SetTempoMap { tempo_map }).changed);
    choose(
        &mut studio,
        track,
        Some(lead),
        vec![(Tick(on), Tick(on + 1), lead)],
    );
    studio
        .freeze_track(
            track,
            FreezeOptions::default()
                .with_sample_rate(8000)
                .with_tail_seconds(0.),
        )
        .unwrap();
    let clip = studio.frozen_track_record(track).unwrap().frozen_clip_id;
    let id = studio.project().clips()[&clip].asset;
    assert_eq!(studio.project().assets()[&id].frames, 1);
}

#[test]
fn bounce_leaves_only_the_configured_edge_before_a_picked_attack() {
    use purloom_core::{EdgeFadeMode, EdgeFades};
    for (length_us, guard_ticks) in [(0, 0), (1000, 2), (4000, 8), (50000, 96)] {
        let temp = TempDir::new("midi-attack-guard");
        let (mut studio, track, _, _, lead) = build_instrument_studio(temp.0.clone());
        if length_us != 4000 {
            assert!(
                studio
                    .commit(Command::SetEdgeFades(EdgeFades {
                        length_us,
                        mode: EdgeFadeMode::Always
                    }))
                    .changed
            );
        }
        choose(
            &mut studio,
            track,
            Some(lead),
            vec![(Tick(480), Tick(1200), lead)],
        );
        check_render(
            &mut studio,
            &temp,
            track,
            false,
            Tick(480 - guard_ticks),
            Tick(1200),
        );
    }
}

enum Companion {
    None,
    Dormant,
    DormantOnly,
    Adjacent,
    EarlyAttack,
}
fn sample_attack(freeze: bool, source: i64, on: i64, companion: Companion) {
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
    use purloom_devices::{SAMPLER_KIND, SAMPLE_SLOT};
    let temp = TempDir::new("midi-pick-sample");
    let (mut studio, track, synth, gain, lead) = build_instrument_studio(temp.0.clone());
    for id in [gain, synth] {
        assert!(studio.commit(Command::RemoveDevice { id }).changed);
    }
    let add = studio.commit(Command::AddDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SAMPLER_KIND).unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::new(),
    });
    assert!(add.changed);
    let sampler = DeviceId(add.changes.created[0]);
    let file = temp.0.join("hit.wav");
    fs::write(
        &file,
        encode_wav(&[0.5; 2048], 1, 48000, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let imported = import_wav_into(&temp.0, &file, studio.project()).unwrap();
    assert!(studio.commit(imported.add_asset()).changed);
    let asset = *studio.project().assets().keys().next().unwrap();
    assert!(
        studio
            .commit(Command::SetDeviceAsset {
                id: sampler,
                slot: ParamKey::new(SAMPLE_SLOT).unwrap(),
                asset: Some(asset)
            })
            .changed
    );
    if source != 0 {
        assert!(
            studio
                .commit(Command::MoveNoteClip {
                    id: lead,
                    start: Tick(source)
                })
                .changed
        );
    }
    let hit = NewNote {
        start: Tick(0),
        length: Tick(PPQ),
        key: 60,
        velocity: 127,
    };
    assert!(
        studio
            .commit(Command::SetNotes {
                clip: lead,
                notes: vec![hit]
            })
            .changed
    );
    let ordinary = matches!(companion, Companion::DormantOnly);
    if !ordinary {
        choose(
            &mut studio,
            track,
            Some(lead),
            vec![(Tick(on), Tick(on + 240), lead)],
        );
    }
    if ordinary || matches!(companion, Companion::Dormant) {
        let id = studio.create_note_clip(track, Tick(0), Tick(PPQ)).unwrap();
        assert!(
            studio
                .commit(Command::AddNotes {
                    clip: id,
                    notes: vec![hit]
                })
                .changed
        );
        choose(&mut studio, track, Some(id), vec![]);
    }
    let early = matches!(companion, Companion::EarlyAttack);
    if matches!(companion, Companion::Adjacent | Companion::EarlyAttack) {
        let id = studio
            .create_note_clip(track, Tick(on - 1), Tick(241))
            .unwrap();
        let neighbor = if early {
            NewNote {
                start: Tick(0),
                length: Tick(36),
                key: 60,
                velocity: 127,
            }
        } else {
            NewNote {
                start: Tick(30),
                length: Tick(36),
                key: 68,
                velocity: 83,
            }
        };
        assert!(
            studio
                .commit(Command::AddNotes {
                    clip: id,
                    notes: vec![neighbor]
                })
                .changed
        );
    }
    let first_attack = if early { on - 1 } else { on };
    let first = (first_attack * 25) as usize;
    let active = render_project_span(studio.project(), &temp.0, 48000, 0, first as u64 + 1);
    assert_eq!(&active[first * 2..], &[0.5, 0.5]);
    let end = if ordinary {
        Tick(source) + studio.project().note_clip(lead).unwrap().length
    } else {
        Tick(on + 240)
    };
    check_render(
        &mut studio,
        &temp,
        track,
        freeze,
        Tick(first_attack - 8),
        end,
    );
}

#[test]
fn freeze_does_not_fade_a_full_level_sample_at_a_late_pick() {
    sample_attack(true, 0, 480, Companion::None);
}
#[test]
fn bounce_does_not_fade_a_full_level_sample_at_a_late_pick() {
    sample_attack(false, 0, 480, Companion::None);
}
#[test]
fn freeze_does_not_fade_the_first_sample_of_a_take_at_its_clip_origin() {
    sample_attack(true, 960, 960, Companion::None);
}
#[test]
fn bounce_does_not_fade_the_first_sample_of_a_take_at_its_clip_origin() {
    sample_attack(false, 960, 960, Companion::None);
}
#[test]
fn freeze_keeps_the_first_sample_when_an_earlier_take_is_unused() {
    sample_attack(true, 960, 960, Companion::Dormant);
}
#[test]
fn bounce_keeps_the_first_sample_when_an_earlier_take_is_unused() {
    sample_attack(false, 960, 960, Companion::Dormant);
}

#[test]
fn freeze_preserves_the_attack_when_an_ordinary_clip_starts_a_tick_earlier() {
    sample_attack(true, 0, 480, Companion::Adjacent);
}
#[test]
fn bounce_preserves_the_attack_when_an_ordinary_clip_starts_a_tick_earlier() {
    sample_attack(false, 0, 480, Companion::Adjacent);
}

#[test]
fn freeze_protects_a_neighbor_that_opens_on_its_first_frame() {
    sample_attack(true, 0, 480, Companion::EarlyAttack);
}
#[test]
fn bounce_protects_a_neighbor_that_opens_on_its_first_frame() {
    sample_attack(false, 0, 480, Companion::EarlyAttack);
}

#[test]
fn freeze_keeps_an_ordinary_attack_when_the_only_take_is_earlier_and_unused() {
    sample_attack(true, 960, 960, Companion::DormantOnly);
}
#[test]
fn bounce_keeps_an_ordinary_attack_when_the_only_take_is_earlier_and_unused() {
    sample_attack(false, 960, 960, Companion::DormantOnly);
}

fn print_through_arrange(freeze: bool) {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};
    let temp = TempDir::new("midi-pick-arrange");
    let (mut studio, track) = shaped_fixture(&temp);
    let scratch = studio
        .create_note_clip(track, Tick(8 * PPQ), Tick(PPQ))
        .unwrap();
    save_atomic(studio.project(), &temp.0.join("project.purloom")).unwrap();
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
    app.dispatch_actions(&[
        V2Action::SelectClip(scratch.0),
        V2Action::DeleteSelectedClip,
    ]);
    assert!(app.studio().project().note_clip(scratch).is_none());
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    let before = app.studio().project().snapshot();
    let history = app.studio().history().undo_len();
    let expected = render_project_span(&before, &temp.0, 48000, 0, 126000);
    assert!(rms(&expected) > 1e-6);
    let action = if freeze {
        V2Action::ToggleFreezeSelectedTrack
    } else {
        V2Action::BounceSelectionOrTrack
    };
    app.dispatch_actions(&[action]);
    let project = app.studio().project();
    assert_eq!(app.studio().is_track_frozen(track), freeze);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    let clip = project
        .audio_clip(ClipId(app.vm().selected_clip_id))
        .expect("an automatic print is selected");
    let asset = &project.assets()[&clip.asset];
    assert_eq!(
        (clip.start, asset.frames),
        (Tick(PPQ - 8), 102200),
        "wrong automatic take span in arrange"
    );
    let (_, _, _, pcm) = read_wav_f32(&temp.0.join(&asset.rel_path));
    assert_eq!(max_abs_diff(&expected[23800 * 2..], &pcm), 0.);
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().history().undo_len(), history);
    assert_eq!(app.studio().project().take_lanes(), before.take_lanes());
    assert_eq!(app.studio().project().clips(), before.clips());
    let restored = render_project_span(app.studio().project(), &temp.0, 48000, 0, 126000);
    assert_eq!(max_abs_diff(&expected, &restored), 0.);
}

#[test]
fn arrange_freeze_of_a_picked_note_preserves_the_attack_and_undo() {
    print_through_arrange(true)
}
#[test]
fn arrange_bounce_without_an_explicit_selection_uses_the_picked_note_span() {
    print_through_arrange(false)
}
