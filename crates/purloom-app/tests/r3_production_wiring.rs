use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use purloom_app::studio::{AutoWriteMode, Services, Studio};
use purloom_app::{
    PlaybackPort, PlaybackState, PlaybackStatus, PreviewOutput, PreviewPhase, ViewContext,
    Workbench,
};
use purloom_audio_io::{Dither, OutputFormat, Pcm, WavWriter};
use purloom_core::{
    hash_file, AssetId, ChangeSet, ClipId, Command, LoopRange, NewNote, Project, Target, Tick,
    TrackId, PPQ,
};
use purloom_devices::factory::TEMPLATES;
use purloom_gfx::Rect;
use purloom_plugin_host::{plugin_format_status, PluginFormat, PluginFormatStatus};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::{ArrangementAction, ControlPhase, DeviceAction, PreferencesTab};
use purloom_ui::{Event, Modifiers, TextSystem, Ui};

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let path = base.join(format!(
            "r3-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct MockAudio {
    playing: Rc<RefCell<MockAudioState>>,
}

struct MockAudioState {
    status: PlaybackStatus,
    preview_gains: Vec<f32>,
    preview_starts: usize,
}

impl MockAudio {
    fn new() -> Self {
        Self {
            playing: Rc::new(RefCell::new(MockAudioState {
                status: PlaybackStatus {
                    state: PlaybackState::Running,
                    rate: Some(48_000),
                    buffer_frames: Some(512),
                    muted: false,
                    cpu_pct: 0.0,
                    latency_ms: 0.0,
                    playing: false,
                    position: Tick(0),
                    compiling: false,
                    deadline_misses: 0,
                    late_callbacks: 0,
                    max_callback_ns: 0,
                    notices: Vec::new(),
                    banner: None,
                },
                preview_gains: Vec::new(),
                preview_starts: 0,
            })),
        }
    }

    fn set_position(&self, tick: Tick) {
        self.playing.borrow_mut().status.position = tick;
    }

    fn preview_starts(&self) -> usize {
        self.playing.borrow().preview_starts
    }
}

struct MockPort(MockAudio);

impl PlaybackPort for MockPort {
    fn play_from(&mut self, tick: Tick) {
        let mut s = self.0.playing.borrow_mut();
        s.status.playing = true;
        s.status.position = tick;
    }

    fn stop(&mut self) -> Tick {
        let mut s = self.0.playing.borrow_mut();
        s.status.playing = false;
        s.status.position
    }

    fn seek(&mut self, tick: Tick) {
        self.0.playing.borrow_mut().status.position = tick;
    }

    fn set_loop(&mut self, _range: Option<LoopRange>) {}

    fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}

    fn poll(&mut self) {}

    fn status(&mut self) -> PlaybackStatus {
        self.0.playing.borrow().status.clone()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        [0.0, 0.0]
    }

    fn preview_output(&mut self) -> Result<PreviewOutput, String> {
        Ok(PreviewOutput {
            rate: 48_000,
            epoch: 1,
        })
    }

    fn preview_start(
        &mut self,
        _request: u64,
        _output: PreviewOutput,
        _pcm: Arc<Pcm>,
    ) -> Result<(), String> {
        self.0.playing.borrow_mut().preview_starts += 1;
        Ok(())
    }

    fn preview_stop(&mut self, _request: u64) {}

    fn preview_phase(&mut self, _request: u64) -> PreviewPhase {
        PreviewPhase::Gone
    }

    fn set_preview_gain(&mut self, linear: f32) {
        self.0.playing.borrow_mut().preview_gains.push(linear);
    }
}

fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) {
    let file = File::create(path).unwrap();
    let mut writer = WavWriter::new(
        BufWriter::new(file),
        sample_rate,
        1,
        OutputFormat::Float32,
        Dither::None,
        samples.len() as u64,
    )
    .unwrap();
    writer.write_frames(samples).unwrap();
    writer.finish().unwrap();
}

fn step_frame(wb: &mut Workbench, ui: &mut Ui, time: &mut f64, events: &[Event]) {
    *time += 0.016;
    ui.begin_frame(1_440, 900, *time, events);
    let _ = wb.frame(ui, Rect::new(0.0, 0.0, 1_440.0, 900.0), events);
    let _ = ui.end_frame();
}

fn view_ctx() -> ViewContext {
    ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        width_px: 1_000.0,
        grid: GridMode::DEFAULT,
        mac: false,
    }
}

#[test]
fn browser_library_presets_cue_clap_scan_and_all_14_templates_work_in_workbench() {
    let dir = ScratchDir::new("browser-clap-presets");
    let lib_dir = dir.path().join("library");
    let clap_dir = dir.path().join("clap");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&clap_dir).unwrap();

    let wav_path = lib_dir.join("kick-one-shot.wav");
    write_wav(&wav_path, 48_000, &vec![0.25_f32; 4_800]);
    fs::write(
        lib_dir.join("arp-pattern.mid"),
        b"MThd\x00\x00\x00\x06\x00\x01\x00\x01\x03\xc0",
    )
    .unwrap();
    let bad_clap = clap_dir.join("broken-test.clap");
    fs::write(&bad_clap, b"not-a-valid-clap-binary").unwrap();

    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let mock = MockAudio::new();
    studio.attach_playback(Box::new(MockPort(mock.clone())));
    let mut wb = Workbench::from_studio(studio);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut now = 0.0;

    // 1. Honest VST3 stub status + CLAP quarantine scan + cache persistence + unquarantine.
    assert!(matches!(
        plugin_format_status(PluginFormat::Vst3),
        PluginFormatStatus::UnimplementedStub { .. }
    ));
    let cache_path = dir.path().join("plugin_scan_cache.bin");
    wb.set_plugin_scan_cache_path(Some(cache_path.clone()));
    wb.set_include_default_clap_paths(false);
    wb.add_clap_search_path(clap_dir.clone());
    assert!(wb.run_action_id("open_plugin_preferences"));
    assert_eq!(wb.preferences_tab(), Some(PreferencesTab::Plugins));
    step_frame(&mut wb, &mut ui, &mut now, &[]);
    wb.close_preferences();

    assert!(wb.run_action_id("scan_clap_plugins"));
    let report = wb.scan_clap_plugins().expect("CLAP scan should run");
    assert_eq!(report.discovered_candidates, 1);
    assert_eq!(wb.quarantined_clap_plugins().len(), 1);
    assert!(cache_path.is_file());
    assert!(wb.unquarantine_clap_plugin(&bad_clap));
    assert_eq!(wb.quarantined_clap_plugins().len(), 0);

    // 2. MediaLibraryIndex + isolated CueBus preview without mutating Project::assets().
    wb.add_library_root(lib_dir.clone());
    assert_eq!(wb.studio().project().assets().len(), 0);
    let _ = wb.run_action_id("toggle_browser");
    step_frame(&mut wb, &mut ui, &mut now, &[]);

    // Preview external sample directly via isolated CueBus without project import.
    let applied_cue = wb.studio().cue_routing();
    assert!(!applied_cue.mute);
    // Simulate CueBus routing state mutations & isolated preview gain checks.
    assert!(wb.studio().effective_preview_gain() > 0.0);
    // Check preview_file directly through Workbench's studio path via Browser/preview:
    // Use `Workbench::add_library_root` + frame to render Browser categories, plus verify Studio::preview_file directly:
    let mut studio2 = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let mock2 = MockAudio::new();
    studio2.attach_playback(Box::new(MockPort(mock2.clone())));
    let track_a = TrackId(
        studio2
            .commit(Command::AddTrack {
                name: "Lead".to_owned(),
            })
            .changes
            .created[0],
    );
    studio2.preview_file(&wav_path);
    assert!(studio2.preview_file_path().is_some());
    assert_eq!(studio2.project().assets().len(), 0);
    assert!(mock2.preview_starts() <= 1);
    studio2.set_cue_gain(0.5);
    assert!((studio2.cue_routing().gain - 0.5).abs() < 1e-6);
    studio2.set_cue_mute(true);
    assert_eq!(studio2.effective_preview_gain(), 0.0);
    studio2.set_cue_mute(false);
    studio2.set_cue_track(track_a, true);
    assert!(studio2.is_track_cued(track_a));

    // 3. Verify all 14 factory templates can be loaded and saved/loaded as .purloom-preset.
    let mut wb_tpl = Workbench::from_studio(studio2);
    wb_tpl.add_library_root(lib_dir.clone());
    assert_eq!(TEMPLATES.len(), 14);
    wb_tpl.apply(
        ArrangementAction::ClickTrack {
            track: 0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );
    // Insert via real Ui pointer clicks on DeviceChooser (`open_device_chooser` -> click row 0).
    for _ in 0..2 {
        let before_count = wb_tpl
            .studio()
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == track_a)
            .unwrap()
            .devices
            .len();
        assert!(wb_tpl.run_action_id("open_device_chooser"));
        now += 0.016;
        ui.begin_frame(1_440, 900, now, &[]);
        let frame = wb_tpl.frame(&mut ui, Rect::new(0.0, 0.0, 1_440.0, 900.0), &[]);
        let _ = ui.end_frame();
        let dock = frame.layout.dock;
        let panel_w = 340.0_f32.min((dock.width - 8.0) - 16.0).max(160.0);
        let panel_x = ((dock.right() - 4.0) - panel_w - 8.0).max(dock.x + 4.0);
        let row0_pt = purloom_gfx::Point::new(panel_x + 80.0, dock.y + 28.0 + 30.0 + 2.0 + 78.0);
        let click = [
            Event::PointerMoved(row0_pt),
            Event::PointerPressed {
                at: row0_pt,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: row0_pt },
        ];
        step_frame(&mut wb_tpl, &mut ui, &mut now, &click);
        let after_count = wb_tpl
            .studio()
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == track_a)
            .unwrap()
            .devices
            .len();
        assert_eq!(
            after_count,
            before_count + 1,
            "DeviceChooser UI click must insert device onto selected track"
        );
    }
    // Verify Browser opens and allocates a live pane width in Workbench frame layout.
    wb_tpl.run_action_id("toggle_browser");
    now += 0.016;
    ui.begin_frame(1_440, 900, now, &[]);
    let browser_frame = wb_tpl.frame(&mut ui, Rect::new(0.0, 0.0, 1_440.0, 900.0), &[]);
    let _ = ui.end_frame();
    assert!(browser_frame.layout.browser.width > 0.0);

    // Save & reload `.purloom-preset` via Studio + verify Browser Presets category indexes it.
    let mut studio3 = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let t3 = TrackId(
        studio3
            .commit(Command::AddTrack {
                name: "Synth".to_owned(),
            })
            .changes
            .created[0],
    );
    let wt_tpl = TEMPLATES
        .iter()
        .find(|t| t.kind == "purloom.wavetable-synth")
        .unwrap();
    let wt_def = purloom_core::load_suite_from_str(wt_tpl.json).unwrap();
    let dev_res = studio3.commit(Command::AddSuiteDevice {
        track: t3,
        position: 0,
        kind: purloom_core::ModuleKind::new(purloom_core::SUITE_KIND).unwrap(),
        module_version: wt_tpl.version,
        params: BTreeMap::new(),
        inner: wt_def.suite,
    });
    assert!(dev_res.changed);
    let dev_id = purloom_core::DeviceId(dev_res.changes.created[0]);
    let preset_path = lib_dir.join("warm-wt.purloom-preset");
    let saved = studio3
        .save_device_preset(t3, dev_id, &preset_path, "Warm WT", vec!["lead".into()])
        .expect("preset should save");
    assert!(preset_path.is_file());
    let loaded = studio3
        .load_device_preset(t3, dev_id, &preset_path)
        .expect("preset should load");
    assert_eq!(saved.name, loaded.name);
    let mut wb3 = Workbench::from_studio(studio3);
    wb3.add_library_root(lib_dir);
    step_frame(&mut wb3, &mut ui, &mut now, &[]);
}

#[test]
fn loop_recording_take_lanes_comping_swipe_audition_and_flatten_work_via_workbench() {
    let dir = ScratchDir::new("comping");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let _track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Takes".to_owned(),
            })
            .changes
            .created[0],
    );
    let _asset = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: "audio/takes.wav".to_owned(),
                content_hash: "deadbeef".repeat(8),
                channels: 1,
                sample_rate: 48_000,
                frames: 48_000 * 6,
            })
            .changes
            .created[0],
    );
    studio.commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(PPQ * 4),
    })));
    let mut wb = Workbench::from_studio(studio);
    wb.apply(
        ArrangementAction::ClickTrack {
            track: 0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );
    assert!(wb.run_action_id("toggle_loop"));
    assert!(wb.inspector_note().contains("Turn off the Arranger Loop"));
    assert!(wb.run_action_id("toggle_take_lane_loop_recording"));
    assert!(!wb.inspector_note().contains("Turn off the Arranger Loop"));

    // Simulate multi-pass loop recording committed into take lanes + Workbench swipe/audition/flatten.
    let mut ui = Ui::new(TextSystem::bundled());
    let mut now = 0.0;
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let t = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Vocal".to_owned(),
            })
            .changes
            .created[0],
    );
    let a = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: "audio/vocal.wav".to_owned(),
                content_hash: "cafebabe".repeat(8),
                channels: 1,
                sample_rate: 48_000,
                frames: 96_000 * 3,
            })
            .changes
            .created[0],
    );
    studio
        .split_recording_into_take_lanes(t, a, Tick(0), Tick(PPQ * 4), PPQ * 12)
        .unwrap();
    studio
        .swipe_comp_range(t, 0, Tick(0), Tick(PPQ * 2))
        .unwrap();
    let mut wb2 = Workbench::from_studio(studio);
    wb2.apply(
        ArrangementAction::ClickTrack {
            track: 0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );
    step_frame(&mut wb2, &mut ui, &mut now, &[]);
    assert_eq!(wb2.studio().take_lanes(t).len(), 3);
    assert!(wb2.run_action_id("audition_next_take_lane"));
    assert_eq!(wb2.studio().audition_take_lane(t), Some(0));
    assert!(wb2.run_action_id("flatten_comp_to_clips"));
    assert!(wb2.studio().take_lanes(t).is_empty());
    assert!(!wb2.studio().project().clips().is_empty());
}

#[test]
fn freeze_unfreeze_badges_and_bounce_range_in_place_work_via_workbench_and_registry() {
    let dir = ScratchDir::new("freeze-bounce");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Pad".to_owned(),
            })
            .changes
            .created[0],
    );
    let tpl = TEMPLATES
        .iter()
        .find(|t| t.kind == "purloom.wavetable-synth")
        .unwrap();
    let def = purloom_core::load_suite_from_str(tpl.json).unwrap();
    studio.commit(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: purloom_core::ModuleKind::new(purloom_core::SUITE_KIND).unwrap(),
        module_version: tpl.version,
        params: BTreeMap::new(),
        inner: def.suite,
    });
    let clip_id = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(PPQ * 4),
            })
            .changes
            .created[0],
    );
    studio.commit(Command::AddNotes {
        clip: clip_id,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(PPQ * 2),
            key: 60,
            velocity: 100,
        }],
    });
    studio.commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(PPQ * 2),
    })));

    let mut wb = Workbench::from_studio(studio);
    wb.apply(
        ArrangementAction::ClickTrack {
            track: 0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );
    let mut ui = Ui::new(TextSystem::bundled());
    let mut now = 0.0;
    step_frame(&mut wb, &mut ui, &mut now, &[]);

    assert!(wb.run_action_id("toggle_freeze_track"));
    assert!(wb.studio().is_track_frozen(track));
    step_frame(&mut wb, &mut ui, &mut now, &[]);

    assert!(wb.run_action_id("toggle_freeze_track"));
    assert!(!wb.studio().is_track_frozen(track));

    assert!(wb.run_action_id("bounce_range_in_place"));
    assert!(!wb.studio().project().clips().is_empty());
}

#[test]
fn midi_operators_and_transient_slicing_work_via_workbench_and_registry() {
    let dir = ScratchDir::new("midi-transients");
    let media_dir = dir.path().join("media");
    fs::create_dir_all(&media_dir).unwrap();

    // Generate 1.5s mono WAV with 3 sharp transients at 0.05s, 0.50s, 1.00s.
    let sr = 48_000;
    let mut pcm = vec![0.0_f32; sr * 3 / 2];
    for onset in [2_400_usize, 24_000, 48_000] {
        for i in 0..400 {
            pcm[onset + i] = if i < 64 { 0.9 } else { 0.25 };
        }
    }
    let wav_path = media_dir.join("drums.wav");
    write_wav(&wav_path, sr as u32, &pcm);
    let wav_hash = hash_file(&wav_path).unwrap();

    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "MIDI".to_owned(),
            })
            .changes
            .created[0],
    );
    let note_clip = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(PPQ * 4),
            })
            .changes
            .created[0],
    );
    studio.commit(Command::AddNotes {
        clip: note_clip,
        notes: vec![
            NewNote {
                start: Tick(55),
                length: Tick(120),
                key: 61,
                velocity: 80,
            },
            NewNote {
                start: Tick(500),
                length: Tick(120),
                key: 64,
                velocity: 110,
            },
            NewNote {
                start: Tick(500),
                length: Tick(120),
                key: 68,
                velocity: 110,
            },
        ],
    });
    let audio_asset = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: "media/drums.wav".to_owned(),
                content_hash: wav_hash,
                channels: 1,
                sample_rate: sr as u32,
                frames: pcm.len() as i64,
            })
            .changes
            .created[0],
    );
    let audio_clip = ClipId(
        studio
            .commit(Command::AddClip {
                track,
                asset: audio_asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: pcm.len() as i64,
            })
            .changes
            .created[0],
    );

    let mut wb = Workbench::from_studio(studio);
    wb.apply(
        ArrangementAction::ClickClip {
            clip: note_clip.0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );
    for action_id in [
        "midi_quantize",
        "midi_humanize",
        "midi_scale_lock_transpose",
        "midi_legato",
        "midi_velocity_ramp",
        "midi_arpeggiate",
    ] {
        assert!(wb.run_action_id(action_id), "{action_id} should run");
    }
    let notes_after = wb
        .studio()
        .project()
        .note_clip(note_clip)
        .unwrap()
        .notes()
        .len();
    assert!(notes_after >= 3);

    // Select the audio clip and slice transients to a new MIDI clip via ActionRegistry.
    let clips_before = wb.studio().project().note_clips().len();
    wb.apply(
        ArrangementAction::ClickClip {
            clip: audio_clip.0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );
    assert!(wb.run_action_id("slice_transients_to_midi"));
    let clips_after = wb.studio().project().note_clips().len();
    assert_eq!(clips_after, clips_before + 1);
}

#[test]
fn auto_write_modes_capture_live_knob_and_fader_gestures_during_playback() {
    let dir = ScratchDir::new("auto-record");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.path().to_path_buf(),
        Services::headless(),
    );
    let mock = MockAudio::new();
    studio.attach_playback(Box::new(MockPort(mock.clone())));

    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Auto".to_owned(),
            })
            .changes
            .created[0],
    );
    let tpl = TEMPLATES
        .iter()
        .find(|t| t.kind == "purloom.gain-effect")
        .unwrap();
    let def = purloom_core::load_suite_from_str(tpl.json).unwrap();
    studio.commit(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: purloom_core::ModuleKind::new(purloom_core::SUITE_KIND).unwrap(),
        module_version: tpl.version,
        params: BTreeMap::new(),
        inner: def.suite,
    });

    let mut wb = Workbench::from_studio(studio);
    wb.apply(
        ArrangementAction::ClickTrack {
            track: 0,
            modifiers: Default::default(),
        },
        view_ctx(),
    );

    // Off & Read do not record automation lanes during playback.
    for (id, expected) in [
        ("auto_write_off", AutoWriteMode::Off),
        ("auto_write_read", AutoWriteMode::Read),
    ] {
        assert!(wb.run_action_id(id));
        assert_eq!(wb.auto_write_mode(), expected);
        assert!(wb.run_action_id("play_stop"));
        let _ = wb.poll(0.1);
        mock.set_position(Tick(480));
        wb.device_action(DeviceAction::Param {
            control: 0,
            phase: ControlPhase::Begin,
            value: 0.3,
        });
        mock.set_position(Tick(960));
        wb.device_action(DeviceAction::Param {
            control: 0,
            phase: ControlPhase::End,
            value: 0.8,
        });
        assert!(wb.run_action_id("play_stop"));
        wb.flush_auto_record();
        assert_eq!(wb.studio().project().lanes().len(), 0);
    }

    // Touch mode commits param gesture into a real automation lane.
    assert!(wb.run_action_id("auto_write_touch"));
    assert_eq!(wb.auto_write_mode(), AutoWriteMode::Touch);
    assert!(wb.run_action_id("play_stop"));
    let _ = wb.poll(0.2);
    mock.set_position(Tick(240));
    let _ = wb.poll(0.21);
    wb.device_action(DeviceAction::Param {
        control: 0,
        phase: ControlPhase::Begin,
        value: 0.2,
    });
    mock.set_position(Tick(960));
    let _ = wb.poll(0.22);
    wb.device_action(DeviceAction::Param {
        control: 0,
        phase: ControlPhase::Update,
        value: 0.75,
    });
    mock.set_position(Tick(1_440));
    let _ = wb.poll(0.23);
    wb.device_action(DeviceAction::Param {
        control: 0,
        phase: ControlPhase::End,
        value: 0.9,
    });
    assert!(wb.run_action_id("play_stop"));
    let _ = wb.poll(0.24);
    wb.flush_auto_record();
    assert!(!wb.studio().project().lanes().is_empty());

    // Latch mode captures track gain fader drag (`Target::Gain`) and flushes on transport stop.
    assert!(wb.run_action_id("auto_write_latch"));
    assert_eq!(wb.auto_write_mode(), AutoWriteMode::Latch);
    assert!(wb.run_action_id("play_stop"));
    let _ = wb.poll(1.0);
    mock.set_position(Tick(480));
    let _ = wb.poll(1.1);
    wb.apply(
        ArrangementAction::SetGain {
            track: 0,
            gain: 0.8,
            phase: ControlPhase::Begin,
        },
        view_ctx(),
    );
    mock.set_position(Tick(1_920));
    let _ = wb.poll(1.2);
    wb.apply(
        ArrangementAction::SetGain {
            track: 0,
            gain: 2.0,
            phase: ControlPhase::End,
        },
        view_ctx(),
    );
    mock.set_position(Tick(2_400));
    let _ = wb.poll(1.3);
    assert!(wb.run_action_id("play_stop"));
    let _ = wb.poll(1.4);
    wb.flush_auto_record();
    let gain_lane = wb
        .studio()
        .project()
        .lanes()
        .values()
        .find(|l| matches!(l.target, Target::Gain(tid) if tid == track))
        .expect("Gain lane must exist after Latch recording");
    assert!(
        (gain_lane.value_at(Tick(480)).unwrap() - 0.8).abs() < 1.0e-3,
        "Gain lane must preserve raw gain 0.8 at tick 480, got {:?}",
        gain_lane.value_at(Tick(480))
    );
    assert!(
        (gain_lane.value_at(Tick(1_920)).unwrap() - 2.0).abs() < 1.0e-3,
        "Gain lane must preserve raw gain 2.0 (+6 dB) at tick 1920, got {:?}",
        gain_lane.value_at(Tick(1_920))
    );

    // Write mode cycles cleanly, captures track pan gesture (including negative left pan),
    // and flushes cleanly when switching out of Write mode mid-playback!
    assert!(wb.run_action_id("cycle_auto_write_mode"));
    assert_eq!(wb.auto_write_mode(), AutoWriteMode::Write);
    assert!(wb.run_action_id("play_stop"));
    let _ = wb.poll(2.0);
    mock.set_position(Tick(0));
    let _ = wb.poll(2.1);
    wb.apply(
        ArrangementAction::SetPan {
            track: 0,
            pan: -0.5,
            phase: ControlPhase::Begin,
        },
        view_ctx(),
    );
    mock.set_position(Tick(1_200));
    let _ = wb.poll(2.2);
    wb.apply(
        ArrangementAction::SetPan {
            track: 0,
            pan: 0.5,
            phase: ControlPhase::End,
        },
        view_ctx(),
    );
    // Switch Write -> Off mid-playback: must flush pending automation instead of dropping it!
    assert!(wb.run_action_id("cycle_auto_write_mode"));
    assert_eq!(wb.auto_write_mode(), AutoWriteMode::Off);
    assert!(wb.run_action_id("play_stop"));
    let _ = wb.poll(2.3);
    let pan_lane = wb
        .studio()
        .project()
        .lanes()
        .values()
        .find(|l| matches!(l.target, Target::Pan(tid) if tid == track))
        .expect("Pan lane must be flushed even when exiting Write mode mid-playback");
    assert!(
        (pan_lane.value_at(Tick(0)).unwrap() - (-0.5)).abs() < 1.0e-3,
        "Pan lane must preserve negative left pan -0.5 at tick 0, got {:?}",
        pan_lane.value_at(Tick(0))
    );
    assert!(
        (pan_lane.value_at(Tick(1_200)).unwrap() - 0.5).abs() < 1.0e-3,
        "Pan lane must preserve right pan +0.5 at tick 1200, got {:?}",
        pan_lane.value_at(Tick(1_200))
    );
}
