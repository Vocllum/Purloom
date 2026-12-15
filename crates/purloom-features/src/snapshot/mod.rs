//! Immutable `StudioViewModel` projected from `purloom_core::Project` and `V2Action` mutations back to `Studio`.

#[cfg(test)]
mod test_fixture;

mod clip_trim;
pub use clip_trim::{AudioTrimVm, AUDIO_EDGE_STALE_NOTICE};
mod project;
mod timeline;
mod types;
mod vm;

pub use project::{
    format_container_layer_gain_db, group_browser_items_by_section, infer_viewport_kind,
    map_surface_widget_kind, parse_warp_mode_label, project_clip_warps,
    project_comp_takes_for_track, project_device_graphs_for_track, project_devices_for_track,
    project_launcher_panel, project_notes_for_clip, project_sends_for_track,
    project_suite_container, project_surface_def, warp_mode_label, CONTAINER_UNITY_GAIN_NORM,
};
#[cfg(test)]
pub(crate) use test_fixture::test_fixture_vm;
pub use timeline::TimelineMap;
pub use types::*;

/// Browser entries that have a self-contained sound source for cue playback.
pub fn browser_preset_has_preview(key: &str) -> bool {
    matches!(
        key.strip_prefix("preset:purloom.basic-synth:"),
        Some("Init" | "Warm Pad" | "Pluck Lead" | "Sub Bass")
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use purloom_core::{
        ClipId, Command, Device, DeviceId, Exposed, ModuleKind, NewNote, ParamKey, PortDir,
        PortDomain, Project, Suite, SuiteInit, SuitePort, Tick, TrackId, SUITE_KIND,
    };

    use super::*;

    #[test]
    fn default_and_empty_from_project_are_clean() {
        let def = StudioViewModel::default();
        assert_eq!(def.project_title, "未命名工程");
        assert!(def.tracks.is_empty());
        assert!(def.clips.is_empty());
        assert!(def.devices.is_empty());
        assert!(def.sends.is_empty());
        assert!(def.midi_notes.is_empty());
        assert!(def.browser_items.is_empty());
        assert_eq!(def.buffer_frames, None);
        assert_eq!(def.cpu_pct, 0.0);
        assert_eq!(def.latency_ms, 0.0);

        let empty_proj = Project::new();
        let vm = StudioViewModel::from_project(&empty_proj, Some("My Blank Song"));
        assert_eq!(vm.project_title, "My Blank Song");
        assert!(vm.tracks.is_empty());
        assert!(vm.clips.is_empty());
        assert!(vm.devices.is_empty());
        assert!(!vm.loop_enabled);
    }

    #[test]
    fn from_project_projects_real_tracks_devices_notes_and_reprojects_selection() {
        let mut project = Project::new();
        let t_keys = project.add_track("Keys").unwrap();
        let t_audio = project.add_track("Audio").unwrap();
        let asset = project
            .add_asset("media/kick.wav", "a".repeat(64), 2, 48_000, 24_000)
            .unwrap();
        let audio_clip = project
            .add_clip(t_audio, asset, Tick(0), 0, 24_000)
            .unwrap();

        let nc = ClipId(project.next_id());
        project
            .apply(Command::AddNoteClip {
                track: t_keys,
                start: Tick(0),
                length: Tick(3_840),
            })
            .unwrap();
        project
            .apply(Command::AddNotes {
                clip: nc,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(960),
                        key: 60,
                        velocity: 100,
                    },
                    NewNote {
                        start: Tick(960),
                        length: Tick(960),
                        key: 64,
                        velocity: 90,
                    },
                ],
            })
            .unwrap();

        let leaf_id = DeviceId(99);
        let target_key = ParamKey::new("cutoff").unwrap();
        let exposed_key = ParamKey::new("cutoff").unwrap();
        let suite = Suite {
            name: "Warm Synth".into(),
            nodes: vec![Device {
                id: leaf_id,
                kind: ModuleKind::new("purloom.svf").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::from([(target_key.clone(), 0.72)]),
                assets: BTreeMap::new(),
                def: 0,
                inner: None,
            }],
            ports: vec![SuitePort {
                key: ParamKey::new("in").unwrap(),
                dir: PortDir::In,
                domain: PortDomain::Event,
                channels: 1,
            }],
            exposed: vec![Exposed {
                key: exposed_key,
                name: "Cutoff".into(),
                node: leaf_id,
                target: target_key,
            }],
            ..Suite::default()
        };
        project
            .apply(Command::AddSuiteDevice {
                track: t_keys,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: 1,
                params: BTreeMap::new(),
                inner: SuiteInit(suite),
            })
            .unwrap();

        let mut vm = StudioViewModel::from_project(&project, Some("Real Song"));
        assert_eq!(vm.project_title, "Real Song");
        assert_eq!(vm.tracks.len(), 2);
        assert_eq!(vm.tracks[0].kind, TrackKindVm::Midi);
        assert_eq!(vm.tracks[0].auto_label, "");
        assert!(vm.tracks[0].auto_points.is_empty());
        assert_eq!(vm.tracks[0].inserts, vec!["Warm Synth"]);
        assert_eq!(vm.tracks[1].kind, TrackKindVm::Audio);

        assert_eq!(vm.clips.len(), 2);
        let ac = vm.clips.iter().find(|c| c.id == audio_clip.0).unwrap();
        assert_eq!(ac.title, "kick");
        assert!(ac.peaks.is_empty());

        assert_eq!(vm.selected_track_id, t_keys.0);
        assert_eq!(vm.devices.len(), 1);
        assert_eq!(
            vm.devices[0].kind,
            DeviceKindVm::Generic {
                suite_id: SUITE_KIND.into(),
                category: "Instrument".into(),
            }
        );
        assert_eq!(vm.devices[0].params.len(), 1);
        assert_eq!(vm.devices[0].params[0].key, "cutoff");
        assert_eq!(vm.devices[0].params[0].label, "Cutoff");
        assert!((vm.devices[0].params[0].value - 0.72).abs() < 1e-5);
        assert_eq!(vm.midi_notes.len(), 2);

        // Switching selected track to Audio clears Keys devices & midi_notes
        vm.selected_track_id = t_audio.0;
        vm.selected_clip_id = audio_clip.0;
        vm.reproject_selection(&project);
        assert!(vm.devices.is_empty());
        assert!(vm.midi_notes.is_empty());
        let _ = TrackId(0);
    }

    #[test]
    fn v2_action_and_control_phase_variants_construct_cleanly() {
        let actions = vec![
            V2Action::NewProject { folder: None },
            V2Action::OpenProject { folder: None },
            V2Action::ImportAudio { files: Vec::new() },
            V2Action::ImportMidi { path: None },
            V2Action::ImportDawproject { path: None },
            V2Action::ExportWav { path: None },
            V2Action::ExportMidi { path: None },
            V2Action::ExportDawproject { path: None },
            V2Action::AddTrack {
                kind: TrackKindVm::Midi,
                name: Some("Lead".into()),
            },
            V2Action::DeleteSelectedTrack,
            V2Action::DeleteSelectedClip,
            V2Action::AddNote {
                clip_id: 1,
                start_tick: 0,
                length_ticks: 480,
                key: 60,
                velocity: 100,
            },
            V2Action::EditNote {
                clip_id: 1,
                note_id: 2,
                start_tick: 480,
                length_ticks: 480,
                key: 62,
                phase: ControlPhase::End,
            },
            V2Action::RemoveNote {
                clip_id: 1,
                note_id: 2,
            },
            V2Action::SetNoteVelocity {
                clip_id: 1,
                note_id: 2,
                velocity: 110,
                phase: ControlPhase::End,
            },
            V2Action::AddDevice {
                track_id: 1,
                kind: "purloom.reverb".into(),
            },
            V2Action::SetDeviceParam {
                device_id: 1,
                param_id: 1024,
                param_key: "mix".into(),
                value: 0.4,
                phase: ControlPhase::Update,
            },
            V2Action::SetBrowserQuery("reverb".into()),
            V2Action::TriggerBrowserItem(1),
            V2Action::MinimizeWindow,
            V2Action::MaximizeWindow,
            V2Action::CloseWindow,
        ];
        assert_eq!(actions.len(), 22);
    }

    #[test]
    fn non_four_four_meter_den_calculates_exact_beat_and_bar_ticks() {
        let mut vm = StudioViewModel::empty(Some("Odd Meter"));
        vm.meter_num = 7;
        vm.meter_den = 8;
        assert!((vm.beat_ticks() - 480.0).abs() < 1e-6);
        assert!((vm.bar_ticks() - 3_360.0).abs() < 1e-6);
        vm.playhead_tick = 0.0;
        assert_eq!(vm.format_playhead_bar_beat(), "1.1.1");
        vm.playhead_tick = 3_360.0;
        assert_eq!(vm.format_playhead_bar_beat(), "2.1.1");
        vm.playhead_tick = 480.0;
        assert_eq!(vm.format_playhead_bar_beat(), "1.2.1");

        vm.meter_num = 4;
        vm.meter_den = 4;
        assert!((vm.beat_ticks() - 960.0).abs() < 1e-6);
        assert!((vm.bar_ticks() - 3_840.0).abs() < 1e-6);
        vm.playhead_tick = 3_840.0;
        assert_eq!(vm.format_playhead_bar_beat(), "2.1.1");
    }
}
