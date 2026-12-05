use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::encode_wav;
use purloom_app::studio::interchange::interchange_to_project_in_folder;
use purloom_app::studio::{
    import_project_smf, interchange_to_project, loss_report_to_json, project_to_interchange,
    NoteTimingMode,
};
use purloom_core::{
    validate_project, Addr, ClipId, Command, DeviceId, LanePoint, ModuleKind, NewNote, ParamKey,
    Project, Shape, Target, Tick, MAX_POINTS_PER_LANE, MAX_TIME, PPQ,
};
use purloom_interchange::{
    AssetIr, AudioClipIr, AutomationCurveShape, AutomationLaneIr, AutomationPointIr,
    AutomationTargetIr, AutomationTargetKind, ChannelIr, ClipContent, ClipIr, ClipLinkId, DeviceIr,
    InterchangeProject, LossDomain, LossItem, LossReport, LossSeverity, MissingPluginPlaceholder,
    NoteIr, PluginFormat, PluginParamBinding, SmfImportOptions, Tick as IrTick, TimeUnit, TrackIr,
    TrackKind as IrTrackKind,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-import-loss-{label}-{}-{}",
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

fn track(
    id: &str,
    lanes: Vec<AutomationLaneIr>,
    clips: Vec<ClipIr>,
    devices: Vec<DeviceIr>,
) -> TrackIr {
    TrackIr {
        id: id.to_owned(),
        name: format!("Track {id}"),
        kind: IrTrackKind::Hybrid,
        parent_id: None,
        color: None,
        channel: ChannelIr {
            id: format!("ch_{id}"),
            ..ChannelIr::default()
        },
        devices,
        clips,
        automation_lanes: lanes,
    }
}

fn interchange_of(tracks: Vec<TrackIr>) -> InterchangeProject {
    InterchangeProject {
        tracks,
        ..InterchangeProject::default()
    }
}

fn target_of(kind: AutomationTargetKind) -> AutomationTargetIr {
    AutomationTargetIr {
        target_id: None,
        track_id: None,
        device_id: None,
        param_id: None,
        channel: None,
        group: None,
        cc: None,
        rpn: None,
        nrpn: None,
        kind,
    }
}

fn lane(id: &str, target: AutomationTargetIr, points: &[(i64, f64)]) -> AutomationLaneIr {
    AutomationLaneIr {
        id: id.to_owned(),
        target,
        unit: None,
        points: points
            .iter()
            .map(|&(tick, value)| AutomationPointIr {
                time: IrTick(tick),
                value,
                raw_u32: None,
                shape: AutomationCurveShape::Linear,
            })
            .collect(),
    }
}

fn note_clip(id: &str, start: i64, length: i64, link: Option<u64>) -> ClipIr {
    ClipIr {
        id: id.to_owned(),
        name: None,
        track_id: "t1".to_owned(),
        link_id: link.map(ClipLinkId),
        reference_clip_id: None,
        start: IrTick(start),
        length: IrTick(length),
        loop_start: None,
        loop_end: None,
        content: ClipContent::Notes {
            notes: vec![NoteIr::new(
                format!("{id}_n0"),
                IrTick(0),
                IrTick(PPQ / 2),
                60,
                0x8000,
            )],
            automation: Vec::new(),
        },
        warp_markers: Vec::new(),
    }
}

fn audio_clip(id: &str, start: i64, link: u64) -> ClipIr {
    ClipIr {
        id: id.to_owned(),
        name: None,
        track_id: "t1".to_owned(),
        link_id: Some(ClipLinkId(link)),
        reference_clip_id: None,
        start: IrTick(start),
        length: IrTick(PPQ * 4),
        loop_start: None,
        loop_end: None,
        content: ClipContent::Audio(AudioClipIr {
            asset_id: "a1".to_owned(),
            sample_rate: Some(48_000),
            channels: Some(2),
            source_offset_seconds: 0.0,
            duration_seconds: 0.05,
            gain_db: 0.0,
            time_unit: TimeUnit::Seconds,
        }),
        warp_markers: Vec::new(),
    }
}

fn dropped_lane_items(report: &LossReport) -> Vec<&LossItem> {
    report
        .items
        .iter()
        .filter(|item| {
            item.severity == LossSeverity::Dropped && item.domain == LossDomain::Automation
        })
        .collect()
}

fn locators(items: &[&LossItem]) -> Vec<String> {
    items
        .iter()
        .map(|item| item.source_locator.clone())
        .collect()
}

#[test]
fn lanes_with_targets_the_project_cannot_carry_are_reported_as_dropped() {
    let points = [(0, 0.5), (PPQ, 0.75)];
    let lanes = vec![
        lane("vol", target_of(AutomationTargetKind::Volume), &points),
        lane(
            "cc7",
            AutomationTargetIr {
                cc: Some(7),
                channel: Some(0),
                ..target_of(AutomationTargetKind::ControlChange)
            },
            &points,
        ),
        lane(
            "bend",
            target_of(AutomationTargetKind::ChannelPitchBend),
            &points,
        ),
        lane("mute", target_of(AutomationTargetKind::Mute), &points),
    ];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        [
            "Track[t1].Lane[cc7]",
            "Track[t1].Lane[bend]",
            "Track[t1].Lane[mute]"
        ],
        "{:#?}",
        report.items
    );
    assert!(
        dropped[0].reason.contains("ControlChange"),
        "{:?}",
        dropped[0]
    );
    assert!(
        dropped[1].reason.contains("ChannelPitchBend"),
        "{:?}",
        dropped[1]
    );
    assert!(dropped[2].reason.contains("Mute"), "{:?}", dropped[2]);
    assert!(dropped
        .iter()
        .all(|item| item.fallback_applied == "lane not imported"));
    assert_eq!(
        project.lanes().len(),
        1,
        "only the volume lane has a place in the project"
    );
    assert!(!report.is_lossless());
    assert_eq!(loss_report_to_json(&report)["counts"]["dropped"], 3);
}

#[test]
fn parameter_lanes_that_name_no_imported_parameter_are_reported_as_dropped() {
    let points = [(0, 0.25), (PPQ, 0.75)];
    let lanes = vec![
        lane("anon", target_of(AutomationTargetKind::Parameter), &points),
        lane("orphan", AutomationTargetIr::parameter("nope"), &points),
    ];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[anon]", "Track[t1].Lane[orphan]"],
        "{:#?}",
        report.items
    );
    assert!(
        dropped[0].reason.contains("no target parameter"),
        "{:?}",
        dropped[0]
    );
    assert!(dropped[1].reason.contains("'nope'"), "{:?}", dropped[1]);
    assert!(project.lanes().is_empty());
    assert!(!report.is_lossless());
}

#[test]
fn a_lane_on_a_missing_plugin_parameter_is_reported_as_dropped() {
    let placeholder = MissingPluginPlaceholder::new(
        "plug_1",
        PluginFormat::Clap,
        "com.example.synth",
        "Missing Synth",
        None,
        None,
        true,
        Vec::new(),
        None,
        vec![PluginParamBinding {
            id: "pm1".to_owned(),
            name: "Cutoff".to_owned(),
            value: Some(0.5),
            min: Some(0.0),
            max: Some(1.0),
            unit: None,
        }],
    );
    let lanes = vec![lane(
        "cutoff",
        AutomationTargetIr::parameter("pm1"),
        &[(0, 0.5), (PPQ, 0.75)],
    )];
    let ir = interchange_of(vec![track(
        "t1",
        lanes,
        Vec::new(),
        vec![DeviceIr::MissingPlugin(placeholder)],
    )]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[cutoff]"],
        "{:#?}",
        report.items
    );
    assert!(dropped[0].reason.contains("'pm1'"), "{:?}", dropped[0]);
    assert!(project.lanes().is_empty());
}

#[test]
fn a_non_finite_point_is_reported_and_the_rest_of_the_lane_is_kept() {
    let lanes = vec![lane(
        "vol",
        target_of(AutomationTargetKind::Volume),
        &[(0, 0.5), (PPQ / 2, f64::NAN), (PPQ, 1.0)],
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[vol]"],
        "{:#?}",
        report.items
    );
    assert!(dropped[0].reason.contains("1 point"), "{:?}", dropped[0]);
    assert!(dropped[0]
        .fallback_applied
        .contains("rest of the lane kept"));
    let kept: Vec<Vec<i64>> = project
        .lanes()
        .values()
        .map(|lane| lane.points().iter().map(|point| point.tick.0).collect())
        .collect();
    assert_eq!(kept, [vec![0, PPQ]]);
    assert!(!report.is_lossless());
}

#[test]
fn a_lane_with_only_non_finite_points_is_reported_and_not_imported() {
    let lanes = vec![lane(
        "bad",
        target_of(AutomationTargetKind::Volume),
        &[(0, f64::NAN), (PPQ, f64::NAN)],
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[bad]"],
        "{:#?}",
        report.items
    );
    assert!(dropped[0].reason.contains("2 point"), "{:?}", dropped[0]);
    assert!(dropped[0].fallback_applied.contains("no usable point"));
    assert!(project.lanes().is_empty());
}

#[test]
fn a_lane_over_the_point_limit_is_reported_and_not_imported() {
    let dense: Vec<(i64, f64)> = (0..=MAX_POINTS_PER_LANE as i64)
        .map(|tick| (tick, 0.5))
        .collect();
    let lanes = vec![lane(
        "dense",
        target_of(AutomationTargetKind::Volume),
        &dense,
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[dense]"],
        "{:#?}",
        report.items
    );
    assert!(
        dropped[0].reason.contains("points per lane"),
        "{:?}",
        dropped[0]
    );
    assert_eq!(dropped[0].fallback_applied, "lane not imported");
    assert!(project.lanes().is_empty());
}

#[test]
fn a_note_clip_link_the_project_refuses_is_reported_and_both_clips_stay() {
    let half = MAX_TIME / 2;
    let clips = vec![
        note_clip("c1", 0, half + 1, Some(1)),
        note_clip("c2", half, 1, Some(1)),
    ];
    let ir = interchange_of(vec![track("t1", Vec::new(), clips, Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    assert_eq!(report.items.len(), 1, "{:#?}", report.items);
    let item = &report.items[0];
    assert_eq!(item.severity, LossSeverity::Degraded);
    assert_eq!(item.domain, LossDomain::Note);
    assert_eq!(item.source_locator, "Clip[c2].Link");
    assert!(item.reason.contains("clip end"), "{item:?}");
    assert_eq!(item.fallback_applied, "clip kept, link not restored");
    assert_eq!(project.note_clips().len(), 2);
    assert!(project.clip_links().is_empty());
    assert!(!report.is_lossless());
}

#[test]
fn audio_clips_that_share_a_link_are_reported_and_both_clips_stay() {
    let dir = TempDir::new("audio-link");
    let clips = vec![audio_clip("ac1", 0, 7), audio_clip("ac2", PPQ * 4, 7)];
    let mut ir = interchange_of(vec![track("t1", Vec::new(), clips, Vec::new())]);
    ir.assets.push(AssetIr::new(
        "a1",
        "audio/loop.wav",
        "loop.wav",
        None,
        encode_wav(&vec![0.25_f32; 4_800 * 2], 48_000),
    ));

    let (project, _statuses, report) = interchange_to_project_in_folder(&ir, &dir.0).unwrap();

    assert_eq!(report.items.len(), 1, "{:#?}", report.items);
    let item = &report.items[0];
    assert_eq!(item.severity, LossSeverity::Degraded);
    assert_eq!(item.domain, LossDomain::Asset);
    assert_eq!(item.source_locator, "Clip[ac2].Link");
    assert!(item.reason.contains("not restored"), "{item:?}");
    assert_eq!(project.clips().len(), 2);
    assert!(project.clip_links().is_empty());
    assert!(!report.is_lossless());
}

fn project_with_lanes_and_a_link() -> Project {
    let mut project = Project::new();
    let lead = project.add_track("Lead").unwrap();
    let gain = ParamKey::new("gain_db").unwrap();
    let device = DeviceId(project.next_id());
    project
        .apply(Command::AddDevice {
            track: lead,
            position: 0,
            kind: ModuleKind::new("purloom.gain").unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::from([(gain.clone(), 0.75)]),
        })
        .unwrap();
    let ramp = |from: f64, to: f64| {
        vec![
            LanePoint {
                tick: Tick(0),
                value: from,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(PPQ * 4),
                value: to,
                shape: Shape::Hold,
            },
        ]
    };
    project
        .apply(Command::AddLane {
            target: Target::Gain(lead),
            points: ramp(0.5, 1.0),
        })
        .unwrap();
    project
        .apply(Command::AddLane {
            target: Target::Param(Addr { device, key: gain }),
            points: ramp(0.25, 0.75),
        })
        .unwrap();
    let note = || NewNote {
        start: Tick::ZERO,
        length: Tick(PPQ),
        key: 60,
        velocity: 100,
    };
    let head = ClipId(project.next_id());
    project
        .apply(Command::AddNoteClip {
            track: lead,
            start: Tick::ZERO,
            length: Tick(PPQ * 4),
        })
        .unwrap();
    project
        .apply(Command::AddNotes {
            clip: head,
            notes: vec![note()],
        })
        .unwrap();
    let follower = ClipId(project.next_id());
    project
        .apply(Command::AddNoteClip {
            track: lead,
            start: Tick(PPQ * 4),
            length: Tick(PPQ * 4),
        })
        .unwrap();
    project
        .apply(Command::AddNotes {
            clip: follower,
            notes: vec![note()],
        })
        .unwrap();
    project
        .apply(Command::LinkClips {
            source: head,
            target: follower,
        })
        .unwrap();
    validate_project(&project).unwrap();
    project
}

#[test]
fn a_project_the_exporter_wrote_comes_back_without_a_single_report_item() {
    let original = project_with_lanes_and_a_link();
    let (ir, _export_report) =
        project_to_interchange(&original, None, NoteTimingMode::ClipRelative);

    let (back, report) = interchange_to_project(&ir).unwrap();

    assert!(report.items.is_empty(), "{:#?}", report.items);
    assert!(report.is_lossless());
    assert_eq!(back.lanes().len(), 2);
    assert_eq!(back.note_clips().len(), 2);
    assert_eq!(back.clip_links().len(), 2);
}

fn midi_file_with_a_controller_and_a_bend() -> Vec<u8> {
    let events: [&[u8]; 5] = [
        &[0x00, 0xB0, 0x07, 0x64],
        &[0x00, 0x90, 0x3C, 0x64],
        &[0x83, 0x60, 0x80, 0x3C, 0x40],
        &[0x00, 0xE0, 0x00, 0x50],
        &[0x00, 0xFF, 0x2F, 0x00],
    ];
    let body = events.concat();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"MThd");
    bytes.extend_from_slice(&6u32.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&960u16.to_be_bytes());
    bytes.extend_from_slice(b"MTrk");
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&body);
    bytes
}

#[test]
fn a_midi_file_with_controller_and_bend_lanes_reports_them_as_dropped() {
    let dir = TempDir::new("midi-lanes");
    let path = dir.0.join("lanes.mid");
    fs::write(&path, midi_file_with_a_controller_and_a_bend()).unwrap();

    let (project, report) = import_project_smf(&path, &SmfImportOptions::default()).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(dropped.len(), 2, "{:#?}", report.items);
    assert!(
        dropped
            .iter()
            .any(|item| item.source_locator.contains("cc7")),
        "{dropped:?}"
    );
    assert!(
        dropped
            .iter()
            .any(|item| item.source_locator.contains("_pb")),
        "{dropped:?}"
    );
    assert_eq!(project.note_clips().len(), 1, "the note is kept");
    assert!(project.lanes().is_empty());
    assert!(!report.is_lossless());
}
