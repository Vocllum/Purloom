use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    AutoWeaveSurface, CommitTiming, MemberCommitAction, Services, ShareMode, Studio,
};
use purloom_app::{render_workbench, write_sample_project, Workbench};
use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, DeviceId, LanePoint, ModuleKind, NewNote,
    NoteExpression, Project, SegmentCurve as CoreSegmentCurve, Shape, Target, Tick, TrackId,
    WarpPin, WarpStretchMode, CLIP_GAIN_MIN_DB as CORE_CLIP_GAIN_MIN_DB, PPQ, SUITE_KIND,
};
use purloom_engine::factory_def;
use purloom_gfx::{rasterize, Command as GfxCommand, Image, Point, Rect, Scene};
use purloom_ui::layout::{inset, split_right};
use purloom_ui::theme::SPACE_2;
use purloom_ui::views::{DeviceMode, StretchAlgorithm, CLIP_GAIN_MIN_DB as UI_CLIP_GAIN_MIN_DB};
use purloom_ui::{Event, Modifiers, TextSystem, Ui};

const PROOF_WIDTH: u32 = 1_440;
const PROOF_HEIGHT: u32 = 900;
const BAR: i64 = PPQ * 4;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r3-3-comm-v2-{label}-{}-{}",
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

fn proof_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target")
        .join("r3_3_proofs");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn assert_valid_png(png: &[u8], expected_w: u32, expected_h: u32) {
    assert!(
        png.len() > 64,
        "PNG output unexpectedly small: {}",
        png.len()
    );
    assert_eq!(
        &png[0..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "missing PNG magic signature"
    );
    assert_eq!(&png[12..16], b"IHDR", "missing PNG IHDR chunk");
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    assert_eq!((w, h), (expected_w, expected_h));
}

fn render_and_save_proof(wb: &mut Workbench, filename: &str) -> (Scene, Image, Vec<u8>) {
    assert!(wb.is_commercial_v2(), "must render in CommercialV2 mode");
    let scene = render_workbench(wb, PROOF_WIDTH, PROOF_HEIGHT, 1.0);
    assert!(
        !scene.commands().is_empty(),
        "CommercialV2 scene must emit draw commands for {filename}"
    );
    let image = rasterize(&scene).expect("rasterize CommercialV2 scene");
    assert_eq!((image.width(), image.height()), (PROOF_WIDTH, PROOF_HEIGHT));
    let png = image.encode_png().expect("encode PNG");
    assert_valid_png(&png, PROOF_WIDTH, PROOF_HEIGHT);
    let out_path = proof_dir().join(filename);
    fs::write(&out_path, &png).expect("write PNG proof");
    (scene, image, png)
}

fn click_at(wb: &mut Workbench, ui: &mut Ui, at: Point, now: &mut f64) -> Scene {
    let area = Rect::new(0.0, 0.0, PROOF_WIDTH as f32, PROOF_HEIGHT as f32);
    let events = [
        Event::PointerMoved(at),
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at },
    ];
    for ev in events {
        *now += 0.016;
        ui.set_theme(wb.theme().clone());
        ui.begin_frame(PROOF_WIDTH, PROOF_HEIGHT, *now, std::slice::from_ref(&ev));
        wb.frame(ui, area, &[ev]);
        let _ = ui.end_frame();
    }
    *now += 0.016;
    ui.set_theme(wb.theme().clone());
    ui.begin_frame(PROOF_WIDTH, PROOF_HEIGHT, *now, &[]);
    wb.frame(ui, area, &[]);
    ui.end_frame()
}

fn open_synth_studio(folder: &Path) -> (Studio, TrackId, DeviceId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder.to_path_buf(),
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

#[test]
fn c01_audio_mix_props_warp_and_curves_wire_live_through_commercial_v2() {
    assert_eq!(UI_CLIP_GAIN_MIN_DB, CORE_CLIP_GAIN_MIN_DB);
    assert_eq!(UI_CLIP_GAIN_MIN_DB, -60.0);
    assert_eq!(
        StretchAlgorithm::ALL,
        [
            StretchAlgorithm::Off,
            StretchAlgorithm::Uniform,
            StretchAlgorithm::RePitch,
            StretchAlgorithm::Beats,
            StretchAlgorithm::Monophonic,
            StretchAlgorithm::Polyphonic,
            StretchAlgorithm::Texture,
        ]
    );

    let temp = TempDir::new("v10-audio-curves");
    write_sample_project(&temp.0).unwrap();
    let mut wb = Workbench::open_commercial_v2(&temp.0).unwrap();
    wb.load_waveforms(|| {});
    wb.wait_waveforms();

    let track_id = wb.project().tracks()[0].id;
    let audio_clip = *wb
        .project()
        .clips()
        .keys()
        .next()
        .expect("sample project must contain an audio clip");

    wb.open_detail_clip(audio_clip);
    let (_scene_before, img_before, _) =
        render_and_save_proof(&mut wb, "v10_audio_warp_curves_before.png");

    let mix = ClipMixProps {
        fade_in_ticks: Tick(480),
        fade_out_ticks: Tick(960),
        fade_in_curve: 0.45,
        fade_out_curve: -0.35,
        gain_db: -54.0,
        loop_enabled: true,
        loop_length_ticks: Some(Tick(BAR)),
        reverse: true,
        pitch_semitones: -3.5,
    };
    let applied_mix = wb.commit(Command::SetClipMixProps {
        clip: audio_clip,
        props: Some(mix),
    });
    assert!(applied_mix.changed);

    let warp = ClipWarpSpec {
        mode: WarpStretchMode::Polyphonic,
        pins: vec![
            WarpPin {
                source_frame: 0,
                song_tick: Tick(0),
                locked: true,
            },
            WarpPin {
                source_frame: 24_000,
                song_tick: Tick(PPQ * 2),
                locked: false,
            },
            WarpPin {
                source_frame: 48_000,
                song_tick: Tick(BAR),
                locked: false,
            },
        ],
    };
    let applied_warp = wb.commit(Command::SetClipWarpSpec {
        clip: audio_clip,
        warp: Some(warp.clone()),
    });
    assert!(applied_warp.changed);

    assert_eq!(wb.studio().clip_mix_props(audio_clip), mix);
    assert_eq!(wb.studio().clip_warp_spec(audio_clip), warp);

    let (_scene_after_audio, img_after_audio, _) =
        render_and_save_proof(&mut wb, "v10_audio_warp_curves_commercial_v2.png");
    assert!(
        !img_before.pixels_equal(&img_after_audio),
        "audio mix/warp changes must visibly alter CommercialV2 AudioClipEditor PNG"
    );

    let lane_applied = wb.commit(Command::AddLane {
        target: Target::Gain(track_id),
        points: vec![
            LanePoint {
                tick: Tick(0),
                value: 0.5,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(BAR),
                value: 1.0,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(BAR * 2),
                value: 0.25,
                shape: Shape::Linear,
            },
        ],
    });
    assert!(lane_applied.changed);
    assert!(
        wb.commit(Command::SetSegmentCurve {
            target: Target::Gain(track_id),
            tick: Tick(0),
            curve: Some(CoreSegmentCurve::SCurve { tension: 0.7 }),
        })
        .changed
    );
    assert!(
        wb.commit(Command::SetSegmentCurve {
            target: Target::Gain(track_id),
            tick: Tick(BAR),
            curve: Some(CoreSegmentCurve::Curve { tension: -0.5 }),
        })
        .changed
    );
    assert_eq!(
        wb.studio().segment_curve(&Target::Gain(track_id), Tick(0)),
        CoreSegmentCurve::SCurve { tension: 0.7 }
    );

    wb.open_detail_automation();
    let (_scene_auto, img_auto, _) =
        render_and_save_proof(&mut wb, "v10_curved_automation_commercial_v2.png");
    assert!(!img_after_audio.pixels_equal(&img_auto));
}

#[test]
fn v10_mpe_note_expression_and_surface_def_render_live_in_commercial_v2() {
    let temp = TempDir::new("v10-mpe-surface");
    let (mut studio, track_id, device_id) = open_synth_studio(&temp.0);

    let clip_applied = studio.commit(Command::AddNoteClip {
        track: track_id,
        start: Tick(0),
        length: Tick(BAR * 2),
    });
    let note_clip = ClipId(clip_applied.changes.created[0]);
    let notes_applied = studio.commit(Command::AddNotes {
        clip: note_clip,
        notes: vec![
            NewNote {
                start: Tick(0),
                length: Tick(PPQ * 2),
                key: 60,
                velocity: 112,
            },
            NewNote {
                start: Tick(PPQ * 2),
                length: Tick(PPQ * 2),
                key: 67,
                velocity: 96,
            },
        ],
    });
    let note_id = purloom_core::NoteId(notes_applied.changes.created[0]);

    let expr = NoteExpression {
        release_velocity: 44,
        pitch_bend_cents: 350.0,
        timbre: 0.72,
        pressure: 0.85,
        gain_db: -4.5,
        pan: -0.35,
        chance: 0.9,
        ..NoteExpression::default()
    };
    assert!(
        studio
            .set_note_expression(note_id, Some(expr.clone()))
            .changed
    );

    let surface = AutoWeaveSurface::synthesize(studio.project(), device_id, 4).unwrap();
    assert!(
        studio
            .set_device_surface(device_id, Some(surface.clone()))
            .changed
    );

    let mut wb = Workbench::from_studio(studio);
    wb.set_commercial_v2(true);

    wb.open_detail_clip(note_clip);
    let (_note_scene, img_mpe, _) =
        render_and_save_proof(&mut wb, "v10_mpe_piano_roll_commercial_v2.png");

    wb.open_detail_devices();
    wb.set_device_mode(DeviceMode::Layout);
    let (_surf_scene, img_surface, _) =
        render_and_save_proof(&mut wb, "v10_mpe_surface_commercial_v2.png");

    assert!(!img_mpe.pixels_equal(&img_surface));
    assert_eq!(wb.studio().note_expression(note_id), expr);
    assert_eq!(wb.studio().device_surface(device_id), Some(&surface));
}

#[test]
fn loom_pool_branch_and_graph_stage_nextbar_swap_in_commercial_v2() {
    let temp = TempDir::new("loom-pool-graph");
    let (mut studio, track_id, device_id) = open_synth_studio(&temp.0);

    let c1_applied = studio.commit(Command::AddNoteClip {
        track: track_id,
        start: Tick(0),
        length: Tick(PPQ * 2),
    });
    let clip_1 = ClipId(c1_applied.changes.created[0]);
    studio.commit(Command::AddNotes {
        clip: clip_1,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(PPQ),
            key: 64,
            velocity: 100,
        }],
    });
    assert!(
        studio
            .duplicate_clip_linked(clip_1, track_id, Tick(PPQ * 2))
            .changed
    );
    let pool_id = match studio.clip_share_mode(clip_1) {
        ShareMode::Linked(id) => id,
        ShareMode::Independent => panic!("expected linked clip pool"),
    };
    let members = studio.clip_pool_members(pool_id);
    assert_eq!(members.len(), 2);
    let clip_2 = members.into_iter().find(|&c| c != clip_1).unwrap();

    let mut pool_stage = studio.begin_pool_stage(pool_id).unwrap();
    pool_stage
        .set_member_action(clip_2, MemberCommitAction::BranchUnique)
        .unwrap();
    let pool_report = studio.commit_pool_stage(pool_stage).unwrap();
    assert_eq!(pool_report.branched_clips, vec![clip_2]);
    assert_eq!(studio.clip_share_mode(clip_2), ShareMode::Independent);

    let mut graph_stage = studio.begin_graph_stage(track_id, device_id).unwrap();
    let woven = graph_stage.auto_weave_surface(4).unwrap();
    let swap_report = studio
        .commit_graph_stage(
            graph_stage,
            CommitTiming::NextBar {
                current_tick: Tick(1200),
                bar_ticks: BAR,
            },
        )
        .unwrap();
    assert_eq!(swap_report.swap_tick, Tick(BAR));
    assert!(swap_report.surface_applied);
    assert_eq!(studio.project().device_surface(device_id), Some(&woven));

    let mut wb = Workbench::from_studio(studio);
    wb.set_commercial_v2(true);
    wb.open_page_arrange();
    wb.open_detail_devices();
    wb.set_device_mode(DeviceMode::Graph);
    let (_graph_scene, img_graph, _) =
        render_and_save_proof(&mut wb, "loom_pool_graph_commercial_v2.png");

    wb.set_device_mode(DeviceMode::Layout);
    let (_layout_scene, img_layout, _) =
        render_and_save_proof(&mut wb, "loom_pool_surface_commercial_v2.png");
    assert!(!img_graph.pixels_equal(&img_layout));
}

#[test]
fn loom_proposal_ghost_diff_overlay_audition_accept_and_d28_chrome() {
    let temp = TempDir::new("loom-proposal-ghost");
    let setup_proposal_studio = |sub: &str| {
        let dir = temp.0.join(sub);
        fs::create_dir_all(&dir).unwrap();
        let (mut studio, track_id, _device_id) = open_synth_studio(&dir);
        let clip_applied = studio.commit(Command::AddNoteClip {
            track: track_id,
            start: Tick(0),
            length: Tick(BAR),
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
        (studio, track_id, clip_id)
    };

    // Render clean Arrangement with zero pending proposals (D28: no Assistant / Ghost Diff chrome).
    let (studio_clean, _, _) = setup_proposal_studio("clean");
    let mut wb_clean = Workbench::from_studio(studio_clean);
    wb_clean.set_commercial_v2(true);
    wb_clean.open_page_arrange();
    let (_clean_scene, img_clean, _) =
        render_and_save_proof(&mut wb_clean, "proposal_clean_d28_commercial_v2.png");

    // Stage a Loom Proposal on an identical project state and render Ghost Diff overlay.
    let (mut studio_prop, track_id, cid2) = setup_proposal_studio("prop");
    let prop_base_rev = studio_prop.revision();
    let prop_id = studio_prop
        .stage_proposal_at(
            prop_base_rev,
            "Chord Lift",
            vec![
                Command::RenameTrack {
                    id: track_id,
                    name: "Lead Triad".to_owned(),
                },
                Command::AddNotes {
                    clip: cid2,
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
            ],
        )
        .unwrap();
    assert_eq!(studio_prop.pending_proposals().len(), 1);

    let mut wb_prop = Workbench::from_studio(studio_prop);
    wb_prop.set_commercial_v2(true);
    wb_prop.open_page_arrange();
    let (prop_scene, img_prop, _) =
        render_and_save_proof(&mut wb_prop, "proposal_ghost_diff_commercial_v2.png");
    assert!(
        !img_clean.pixels_equal(&img_prop),
        "pending proposal Ghost Diff overlay must visibly render in CommercialV2"
    );

    // Locate the Ghost Diff review bar via its 1px bottom accent_modulation separator line and
    // click real "Audition" and "Accept" buttons through Workbench::frame pointer events.
    let accent = wb_prop.theme().palette.accent_modulation;
    let bar_sep = prop_scene
        .commands()
        .iter()
        .find_map(|cmd| match cmd {
            GfxCommand::Rect { rect, color, .. }
                if (rect.height - 1.0).abs() < 0.01 && rect.width > 300.0 && *color == accent =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("Ghost Diff review bar accent separator must be present in scene");

    let bar_rect = Rect::new(bar_sep.x, bar_sep.y - 29.0, bar_sep.width, 30.0);
    let (btn_area, _) = split_right(inset(bar_rect, SPACE_2, 2.0), 216.0);
    let audition_pt = Point::new(btn_area.x + 34.0, btn_area.center().y);
    let accept_pt = Point::new(btn_area.x + 68.0 + 4.0 + 34.0, btn_area.center().y);

    let mut ui = Ui::new(TextSystem::bundled());
    let mut now = 0.1;
    let _ = click_at(&mut wb_prop, &mut ui, audition_pt, &mut now);
    assert_eq!(
        wb_prop.studio().pending_proposals().len(),
        1,
        "Audition must leave proposal pending without mutating live project"
    );

    let _ = click_at(&mut wb_prop, &mut ui, accept_pt, &mut now);
    assert!(
        wb_prop.studio().pending_proposals().is_empty(),
        "Accept button click must commit proposal {prop_id}"
    );
    assert_eq!(
        wb_prop.project().track(track_id).unwrap().name,
        "Lead Triad"
    );
    assert_eq!(wb_prop.project().note_clip(cid2).unwrap().notes().len(), 3);

    let (_after_scene, img_after, _) =
        render_and_save_proof(&mut wb_prop, "proposal_accepted_commercial_v2.png");
    assert!(!img_prop.pixels_equal(&img_after));
}
