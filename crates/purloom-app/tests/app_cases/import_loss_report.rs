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
    Project, Shape, Target, Tick, MAX_GAIN, MAX_POINTS_PER_LANE, MAX_TIME, PPQ,
};
use purloom_interchange::{
    export_dawproject_bytes, import_dawproject_bytes, AssetIr, AudioClipIr, AutomationCurveShape,
    AutomationLaneIr, AutomationPointIr, AutomationTargetIr, AutomationTargetKind, ChannelIr,
    ClipContent, ClipIr, ClipLinkId, DeviceIr, InterchangeProject, LossDomain, LossItem,
    LossReport, LossSeverity, MissingPluginPlaceholder, NoteIr, PluginFormat, PluginParamBinding,
    SmfImportOptions, Tick as IrTick, TimeUnit, TrackIr, TrackKind as IrTrackKind,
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
        muted: false,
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
        muted: false,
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
fn audio_clips_that_share_a_link_are_restored_as_linked_clips_losslessly() {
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

    assert!(report.items.is_empty(), "{:#?}", report.items);
    assert!(report.is_lossless());
    assert_eq!(project.clips().len(), 2);
    assert_eq!(project.clip_links().len(), 2);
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

fn kept_points(project: &Project) -> Vec<Vec<(i64, f64)>> {
    project
        .lanes()
        .values()
        .map(|lane| {
            lane.points()
                .iter()
                .map(|point| (point.tick.0, point.value))
                .collect()
        })
        .collect()
}

fn missing_synth() -> DeviceIr {
    DeviceIr::MissingPlugin(MissingPluginPlaceholder::new(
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
    ))
}

#[test]
fn an_infinite_point_is_reported_and_never_clamped_to_the_end_of_its_range() {
    let lanes = vec![
        lane(
            "gain",
            target_of(AutomationTargetKind::Volume),
            &[(0, f64::INFINITY), (PPQ, 0.5)],
        ),
        lane(
            "pan",
            target_of(AutomationTargetKind::Pan),
            &[(0, f64::NEG_INFINITY), (PPQ, 0.25)],
        ),
    ];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[gain]", "Track[t1].Lane[pan]"],
        "{:#?}",
        report.items
    );
    assert!(
        dropped
            .iter()
            .all(|item| item.reason.contains("1 point") && item.reason.contains("non-finite")),
        "{dropped:?}"
    );
    assert_eq!(kept_points(&project), [vec![(PPQ, 0.5)], vec![(PPQ, 0.25)]]);
    assert!(!report.is_lossless());
}

#[test]
fn a_lane_of_nothing_but_infinities_is_reported_and_not_imported() {
    let lanes = vec![lane(
        "gain",
        target_of(AutomationTargetKind::Volume),
        &[(0, f64::INFINITY), (PPQ, f64::NEG_INFINITY)],
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(
        locators(&dropped),
        ["Track[t1].Lane[gain]"],
        "{:#?}",
        report.items
    );
    assert!(dropped[0].reason.contains("2 point"), "{:?}", dropped[0]);
    assert!(dropped[0].fallback_applied.contains("no usable point"));
    assert!(project.lanes().is_empty());
}

#[test]
fn nan_and_both_infinities_in_one_lane_are_counted_in_one_item() {
    let lanes = vec![lane(
        "gain",
        target_of(AutomationTargetKind::Volume),
        &[
            (0, f64::NAN),
            (PPQ / 4, f64::INFINITY),
            (PPQ / 2, f64::NEG_INFINITY),
            (PPQ, 1.0),
        ],
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    let dropped = dropped_lane_items(&report);
    assert_eq!(dropped.len(), 1, "{:#?}", report.items);
    assert!(dropped[0].reason.contains("3 point"), "{:?}", dropped[0]);
    assert_eq!(kept_points(&project), [vec![(PPQ, 1.0)]]);
}

#[test]
fn a_finite_value_beyond_the_range_is_still_clamped_and_kept() {
    let lanes = vec![lane(
        "gain",
        target_of(AutomationTargetKind::Volume),
        &[(0, 1.0e9), (PPQ, 0.5)],
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    assert_eq!(
        kept_points(&project),
        [vec![(0, f64::from(MAX_GAIN)), (PPQ, 0.5)]]
    );
    assert!(
        report
            .items
            .iter()
            .all(|item| !item.reason.contains("non-finite")),
        "{:#?}",
        report.items
    );
}

#[test]
fn a_lane_without_points_is_not_reported_whatever_its_target() {
    let lanes = vec![
        lane(
            "cc7_empty",
            AutomationTargetIr {
                cc: Some(7),
                channel: Some(0),
                ..target_of(AutomationTargetKind::ControlChange)
            },
            &[],
        ),
        lane("orphan_empty", AutomationTargetIr::parameter("nope"), &[]),
        lane(
            "anon_empty",
            target_of(AutomationTargetKind::Parameter),
            &[],
        ),
        lane("mute_empty", target_of(AutomationTargetKind::Mute), &[]),
        lane(
            "bend",
            target_of(AutomationTargetKind::ChannelPitchBend),
            &[(0, 0.5)],
        ),
    ];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (_project, report) = interchange_to_project(&ir).unwrap();

    assert_eq!(
        locators(&dropped_lane_items(&report)),
        ["Track[t1].Lane[bend]"],
        "{:#?}",
        report.items
    );
}

#[test]
fn a_lane_without_points_on_a_target_the_project_carries_adds_nothing() {
    let lanes = vec![
        lane("gain_empty", target_of(AutomationTargetKind::Volume), &[]),
        lane("pan_empty", target_of(AutomationTargetKind::Pan), &[]),
    ];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), Vec::new())]);

    let (project, report) = interchange_to_project(&ir).unwrap();

    assert!(project.lanes().is_empty());
    assert!(report.items.is_empty(), "{:#?}", report.items);
    assert!(report.is_lossless());
}

#[test]
fn importing_an_archive_keeps_the_loss_summary_visible_on_the_unsaved_copy() {
    use purloom_app::{studio::Services, V2HeadlessApp};
    use purloom_features::V2Action;

    let dir = TempDir::new("archive-notice");
    let path = dir.0.join("合成器.dawproject");
    let lanes = vec![lane(
        "cutoff",
        AutomationTargetIr::parameter("pm1"),
        &[(0, 0.7)],
    )];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), vec![missing_synth()])]);
    let (bytes, _) = export_dawproject_bytes(&ir).unwrap();
    fs::write(&path, bytes).unwrap();

    let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
    app.dispatch_actions(&[V2Action::ImportDawproject { path: Some(path) }]);
    let toast = &app.workbench().active_toast().unwrap().message;
    assert!(
        toast.contains("已导入 DAWproject") && toast.contains("已丢弃 1"),
        "{toast}"
    );
    assert_eq!(app.vm().project_title, "合成器");
    assert!(app.vm().is_dirty);
}

#[test]
fn an_empty_points_element_in_a_dawproject_file_is_not_reported_as_a_lost_lane() {
    let lanes = vec![lane("cutoff", AutomationTargetIr::parameter("pm1"), &[])];
    let ir = interchange_of(vec![track("t1", lanes, Vec::new(), vec![missing_synth()])]);
    let (bytes, _export_report) = export_dawproject_bytes(&ir).unwrap();
    let (parsed, _parse_report) = import_dawproject_bytes(&bytes).unwrap();
    let parsed_lanes: Vec<&AutomationLaneIr> = parsed
        .tracks
        .iter()
        .flat_map(|track| track.automation_lanes.iter())
        .collect();
    assert_eq!(
        parsed_lanes.len(),
        1,
        "the parser keeps a Points element without points as a lane"
    );
    assert!(parsed_lanes[0].points.is_empty());

    let (project, report) = interchange_to_project(&parsed).unwrap();

    assert!(
        dropped_lane_items(&report).is_empty(),
        "{:#?}",
        report.items
    );
    assert!(project.lanes().is_empty());
}

fn import_with_one_audio_asset(clips: Vec<ClipIr>, label: &str) -> (Project, LossReport) {
    let dir = TempDir::new(label);
    let mut ir = interchange_of(vec![track("t1", Vec::new(), clips, Vec::new())]);
    ir.assets.push(AssetIr::new(
        "a1",
        "audio/loop.wav",
        "loop.wav",
        None,
        encode_wav(&vec![0.25_f32; 4_800 * 2], 48_000),
    ));
    let (project, _statuses, report) = interchange_to_project_in_folder(&ir, &dir.0).unwrap();
    (project, report)
}

#[test]
fn note_clips_after_an_audio_clip_still_link_to_the_first_note_clip() {
    let clips = vec![
        note_clip("n1", 0, PPQ, Some(7)),
        audio_clip("ac", PPQ * 4, 7),
        note_clip("n2", PPQ * 8, PPQ, Some(7)),
    ];

    let (project, report) = import_with_one_audio_asset(clips, "mixed-link");

    assert_eq!(project.note_clips().len(), 2);
    assert_eq!(project.clips().len(), 1);
    assert_eq!(
        project.clip_links().len(),
        2,
        "the two note clips share one link: {:#?}",
        report.items
    );
    assert_eq!(report.items.len(), 1, "{:#?}", report.items);
    let item = &report.items[0];
    assert_eq!(item.severity, LossSeverity::Degraded);
    assert_eq!(item.domain, LossDomain::Asset);
    assert_eq!(item.source_locator, "Clip[ac].Link");
    assert!(
        item.reason.contains("refused the audio clip link"),
        "{item:?}"
    );
}

#[test]
fn a_link_across_the_two_clip_kinds_is_reported_for_the_clips_that_cannot_join_it() {
    let (project, report) = import_with_one_audio_asset(
        vec![
            note_clip("nc", 0, PPQ, Some(7)),
            audio_clip("ac", PPQ * 4, 7),
        ],
        "notes-first",
    );
    assert_eq!(
        locators(&report.items.iter().collect::<Vec<_>>()),
        ["Clip[ac].Link"],
        "{:#?}",
        report.items
    );
    assert!(project.clip_links().is_empty());

    let (project, report) = import_with_one_audio_asset(
        vec![
            audio_clip("ac", 0, 7),
            note_clip("n1", PPQ * 4, PPQ, Some(7)),
            note_clip("n2", PPQ * 8, PPQ, Some(7)),
        ],
        "audio-first",
    );
    assert_eq!(
        locators(&report.items.iter().collect::<Vec<_>>()),
        ["Clip[n1].Link", "Clip[n2].Link"],
        "{:#?}",
        report.items
    );
    assert!(report
        .items
        .iter()
        .all(|item| item.severity == LossSeverity::Degraded && item.domain == LossDomain::Note));
    assert!(project.clip_links().is_empty());
}

#[test]
fn audio_launcher_clips_gain_and_warp_markers_are_preserved_across_import_and_export() {
    let dir = TempDir::new("audio-fidelity");
    let mut aclip = audio_clip("ac_main", 0, 11);
    if let ClipContent::Audio(ref mut aud) = aclip.content {
        aud.gain_db = -4.5;
    }
    aclip.warp_markers = vec![
        purloom_interchange::WarpMarkerIr {
            source_time: 0.0,
            beat_time: 0.0,
            time_unit: TimeUnit::Beats,
        },
        purloom_interchange::WarpMarkerIr {
            source_time: 0.025,
            beat_time: 1.0,
            time_unit: TimeUnit::Beats,
        },
    ];

    let mut lclip = audio_clip("ac_launch", 0, 12);
    lclip.link_id = None;
    if let ClipContent::Audio(ref mut aud) = lclip.content {
        aud.gain_db = 3.0;
    }

    let mut ir = interchange_of(vec![track("t1", Vec::new(), vec![aclip], Vec::new())]);
    ir.scenes.push(purloom_interchange::SceneIr {
        id: "sc0".to_owned(),
        name: "Scene 1".to_owned(),
        index: 0,
    });
    ir.launcher_slots.push(purloom_interchange::LauncherSlotIr {
        id: "slot0".to_owned(),
        track_id: "t1".to_owned(),
        scene_id: "sc0".to_owned(),
        clip: lclip,
    });
    ir.assets.push(AssetIr::new(
        "a1",
        "audio/loop.wav",
        "loop.wav",
        None,
        encode_wav(&vec![0.25_f32; 4_800 * 2], 48_000),
    ));

    let (project, _statuses, report) = interchange_to_project_in_folder(&ir, &dir.0).unwrap();
    assert!(report.is_lossless(), "{:#?}", report.items);

    // Arrangement audio clip preserves gain_db and warp markers
    let main_clip_id = *project.clips().keys().next().expect("arrangement clip");
    let props = project
        .clip_mix_props(main_clip_id)
        .expect("gain_db preserved");
    assert!((props.gain_db - (-4.5)).abs() < 1e-4);
    let warp = project
        .clip_warp_spec(main_clip_id)
        .expect("warp markers preserved");
    assert_eq!(warp.mode, purloom_core::WarpStretchMode::Beats);
    assert_eq!(warp.pins.len(), 2);
    assert_eq!(warp.pins[1].song_tick, Tick(PPQ));

    // Audio launcher clip is materialized into launcher slot with gain preserved
    assert_eq!(project.launcher_slots().len(), 1);
    let launcher_clip = project.launcher_slots().values().next().unwrap();
    let purloom_core::LauncherClip::Audio(laudio) = launcher_clip else {
        panic!("expected audio launcher clip");
    };
    let lprops = project
        .clip_mix_props(laudio.id)
        .expect("launcher audio gain_db preserved");
    assert!((lprops.gain_db - 3.0).abs() < 1e-4);
}

#[test]
fn q9_report_covers_all_degraded_and_dropped_categories_with_unified_severity() {
    let mut t1 = track(
        "t1",
        vec![lane(
            "vol_dup",
            target_of(AutomationTargetKind::Volume),
            &[(0, 0.5), (0, 0.75), (-10, 50.0)],
        )],
        vec![
            ClipIr {
                id: "c_loop".to_owned(),
                name: None,
                track_id: "t1".to_owned(),
                link_id: None,
                reference_clip_id: Some("ref_x".to_owned()),
                muted: false,
                start: IrTick(0),
                length: IrTick(PPQ),
                loop_start: Some(IrTick(0)),
                loop_end: Some(IrTick(PPQ / 2)),
                content: ClipContent::Notes {
                    notes: vec![NoteIr::new("n0", IrTick(0), IrTick(PPQ / 2), 60, 0x8000)],
                    automation: vec![lane(
                        "clip_auto",
                        target_of(AutomationTargetKind::Volume),
                        &[(0, 0.5)],
                    )],
                },
                warp_markers: Vec::new(),
            },
            ClipIr {
                id: "c_cont".to_owned(),
                name: None,
                track_id: "t1".to_owned(),
                link_id: None,
                reference_clip_id: None,
                muted: false,
                start: IrTick(0),
                length: IrTick(PPQ * 4),
                loop_start: None,
                loop_end: None,
                content: ClipContent::Container(vec![note_clip("c_child", PPQ, PPQ, None)]),
                warp_markers: Vec::new(),
            },
            audio_clip("ac_missing_media", PPQ * 8, 99),
        ],
        vec![DeviceIr::Builtin(purloom_interchange::BuiltinDeviceIr {
            id: "d1".to_owned(),
            kind: "purloom.gain".to_owned(),
            dawproject_role: "Gain".to_owned(),
            name: "Gain".to_owned(),
            enabled: true,
            params: vec![
                PluginParamBinding {
                    id: "p_nan".to_owned(),
                    name: "gain_db".to_owned(),
                    value: Some(f64::NAN),
                    min: Some(0.0),
                    max: Some(1.0),
                    unit: None,
                },
                PluginParamBinding {
                    id: "p_badname".to_owned(),
                    name: "".to_owned(),
                    value: Some(0.5),
                    min: None,
                    max: None,
                    unit: None,
                },
            ],
        })],
    );
    t1.parent_id = Some("missing_group".to_owned());
    t1.channel.volume = f64::NAN;
    t1.channel.pan = 9.0;
    t1.channel.sends.push(purloom_interchange::SendIr {
        id: "self_send".to_owned(),
        destination_id: "t1".to_owned(),
        gain: 1.0,
        pan: None,
        tap: purloom_interchange::SendTap::PostFader,
        enabled: true,
    });

    let mut ir = interchange_of(vec![t1]);
    ir.transport.loop_range = Some(purloom_interchange::LoopRange {
        start: IrTick(100),
        end: IrTick(50),
        enabled: true,
    });
    ir.transport
        .time_signatures
        .push(purloom_interchange::TimeSigPoint {
            tick: IrTick(0),
            meter: purloom_interchange::Meter {
                numerator: 0,
                denominator: 4,
            },
        });
    ir.launcher_slots.push(purloom_interchange::LauncherSlotIr {
        id: "slot_bad_track".to_owned(),
        track_id: "no_such_track".to_owned(),
        scene_id: "sc0".to_owned(),
        clip: note_clip("lc1", 0, PPQ, None),
    });
    ir.launcher_slots.push(purloom_interchange::LauncherSlotIr {
        id: "slot_bad_scene".to_owned(),
        track_id: "t1".to_owned(),
        scene_id: "no_such_scene".to_owned(),
        clip: note_clip("lc2", 0, PPQ, None),
    });

    let (_project, report) = interchange_to_project(&ir).unwrap();
    assert!(!report.is_lossless());
    // Every non-Info item uses unified Dropped or Degraded severity (no Warning/Approximated)
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.severity, LossSeverity::Dropped | LossSeverity::Degraded)),
        "expected unified Dropped/Degraded severities, got {:#?}",
        report.items
    );

    let has = |needle: &str, sev: LossSeverity| {
        report
            .items
            .iter()
            .any(|i| i.source_locator.contains(needle) && i.severity == sev)
    };
    assert!(has("Transport.LoopRange", LossSeverity::Dropped));
    assert!(has("Transport.TimeSignature", LossSeverity::Degraded));
    assert!(has("Track[t1].volume", LossSeverity::Degraded));
    assert!(has("Track[t1].pan", LossSeverity::Degraded));
    assert!(has(
        "Track[t1].parent=missing_group",
        LossSeverity::Degraded
    ));
    assert!(has("Track[t1].Send[self_send]", LossSeverity::Dropped));
    assert!(has(
        "Track[t1].Device[d1].Param[gain_db]",
        LossSeverity::Dropped
    ));
    assert!(has("Track[t1].Lane[vol_dup]", LossSeverity::Degraded));
    assert!(has("Clip[c_loop].Loop", LossSeverity::Degraded));
    assert!(has("Clip[c_loop].Reference", LossSeverity::Degraded));
    assert!(has("Clip[c_loop].Automation", LossSeverity::Dropped));
    assert!(has("Clip[c_cont].Container", LossSeverity::Degraded));
    assert!(has("Clip[ac_missing_media]", LossSeverity::Dropped));
    assert!(has("LauncherSlot[slot_bad_track]", LossSeverity::Dropped));
    assert!(has("LauncherSlot[slot_bad_scene]", LossSeverity::Degraded));

    // Text summary truncates at 10 items + "... and N more item(s)"
    let lines = purloom_app::studio::interchange::format_loss_report_text_lines(&report, 10);
    assert_eq!(lines.len(), 11);
    assert!(lines[10].contains("more item(s)"));

    // Chinese GUI summary notice distinguishes 已丢弃 and 降级
    let zh = purloom_app::studio::interchange::format_loss_report_notice_zh("MIDI", &report)
        .expect("non-lossless report produces Chinese notice");
    assert!(zh.contains("已丢弃") && zh.contains("降级"), "{zh}");
}

#[test]
fn q9_audio_clip_mute_roundtrips_through_native_arrangement_links_and_launcher_at_zero_gain() {
    use purloom_interchange::xml::parse_xml;
    use purloom_interchange::zip_container::{
        read_zip_entries, write_zip_entries, ZipLimits, ZipMethod,
    };

    let dir = TempDir::new("audio-clip-enable");
    let xml = br#"<Project version="1.0">
      <Structure><Track id="t" name="Audio" contentType="audio"/></Structure>
      <Arrangement><Lanes track="t"><Clips>
        <Clip id="source" time="0" duration="1" enable="false">
          <Audio timeUnit="seconds" duration="0.5" gain="0"><File path="audio/shared.wav"/></Audio>
        </Clip>
        <Clip id="arr_alias" time="1" duration="1" reference="source"/>
      </Clips></Lanes></Arrangement>
      <Scenes><Scene id="s" name="Scene">
        <ClipSlot track="t"><Clip id="slot_alias" time="0" duration="1" enable="false" reference="source"/></ClipSlot>
      </Scene></Scenes>
    </Project>"#;
    let wav = encode_wav(&vec![0.25; 48_000], 48_000);
    let archive = write_zip_entries(
        [
            ("project.xml", xml.as_slice()),
            ("audio/shared.wav", wav.as_slice()),
        ],
        ZipMethod::Stored,
    )
    .unwrap();
    let (ir, parse_loss) = import_dawproject_bytes(&archive).unwrap();
    assert!(parse_loss.is_lossless(), "{parse_loss:?}");
    let (project, _, loss) = interchange_to_project_in_folder(&ir, &dir.0).unwrap();
    assert!(loss.is_lossless(), "{loss:?}");
    let root = project
        .clips()
        .values()
        .find(|clip| clip.start == Tick(0))
        .unwrap();
    let alias = project
        .clips()
        .values()
        .find(|clip| clip.start == Tick(PPQ))
        .unwrap();
    let slot = project.launcher_slots().values().next().unwrap().id();
    assert_eq!(root.asset, alias.asset);
    assert_eq!(
        project.clip_links().get(&root.id),
        project.clip_links().get(&alias.id)
    );
    assert_eq!(
        project.clip_links().get(&root.id),
        project.clip_links().get(&slot)
    );
    assert!(project.clip_links().contains_key(&root.id));
    assert_eq!(
        project
            .clip_mix_props(root.id)
            .expect("muted audio needs properties even with zero dB gain")
            .gain_db,
        0.0
    );
    assert_eq!(
        project
            .clip_mix_props(slot)
            .expect("zero dB mute must reach the launcher copy")
            .gain_db,
        0.0
    );
    assert!(project
        .clip_mix_props(alias.id)
        .is_none_or(|p| p.gain_db == 0.0));

    let (out_ir, export_loss) =
        project_to_interchange(&project, Some(&dir.0), NoteTimingMode::ClipRelative);
    assert!(export_loss.is_lossless(), "{export_loss:?}");
    let (out, encode_loss) = export_dawproject_bytes(&out_ir).unwrap();
    assert!(encode_loss.is_lossless(), "{encode_loss:?}");
    let entries = read_zip_entries(&out, &ZipLimits::default()).unwrap();
    let root_tag = parse_xml(std::str::from_utf8(&entries["project.xml"]).unwrap()).unwrap();
    let arrangement = root_tag
        .child("Arrangement")
        .unwrap()
        .child("Lanes")
        .unwrap()
        .child("Clips")
        .unwrap();
    let by_id = |id: ClipId| {
        let name = format!("aclip_{}", id.0);
        arrangement
            .children_named("Clip")
            .find(|clip| clip.attr("id") == Some(name.as_str()))
            .unwrap()
    };
    let source = by_id(root.id);
    assert_eq!(source.attr("enable"), Some("false"));
    let audible = by_id(alias.id);
    assert!(!matches!(audible.attr("enable"), Some("false" | "0")));
    let timeline = source
        .child("Audio")
        .unwrap()
        .attr("id")
        .expect("native linked audio must have a timeline target");
    assert_eq!(audible.attr("reference"), Some(timeline));
    let launcher = root_tag
        .child("Scenes")
        .unwrap()
        .child("Scene")
        .unwrap()
        .child("ClipSlot")
        .unwrap()
        .child("Clip")
        .unwrap();
    assert_eq!(launcher.attr("enable"), Some("false"));
    assert_eq!(launcher.attr("reference"), Some(timeline));
}

#[test]
fn q9_reports_unsupported_note_and_container_clip_mute_without_losing_the_notes() {
    use purloom_interchange::zip_container::{write_zip_entries, ZipMethod};

    let xml = br#"<Project version="1.0">
      <Structure><Track id="t" name="Notes" contentType="notes"/></Structure>
      <Arrangement><Lanes track="t"><Clips>
        <Clip id="muted_notes" time="0" duration="1" enable="false">
          <Notes><Note time="0" duration="0.5" key="60"/></Notes>
        </Clip>
        <Clip id="muted_container" time="1" duration="1" enable="false"><Clips>
          <Clip id="child_notes" time="0" duration="1"><Notes><Note time="0" duration="0.5" key="64"/></Notes></Clip>
        </Clips></Clip>
      </Clips></Lanes></Arrangement>
    </Project>"#;
    let archive = write_zip_entries([("project.xml", xml.as_slice())], ZipMethod::Stored).unwrap();
    let (ir, _) = import_dawproject_bytes(&archive).unwrap();
    let (project, loss) = interchange_to_project(&ir).unwrap();
    let mut keys: Vec<_> = project
        .note_clips()
        .values()
        .flat_map(|clip| clip.notes().iter().map(|note| note.key))
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, [60, 64]);
    assert!(!loss.is_lossless());
    for (id, domain) in [
        ("muted_notes", LossDomain::Note),
        ("muted_container", LossDomain::Metadata),
    ] {
        let locator = format!("Clip[{id}].Mute");
        assert!(
            loss.items
                .iter()
                .any(|entry| entry.source_locator == locator
                    && entry.severity == LossSeverity::Dropped
                    && entry.domain == domain),
            "{locator}: {loss:?}"
        );
    }
}
