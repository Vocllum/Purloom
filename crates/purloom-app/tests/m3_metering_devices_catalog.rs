use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    CatalogCategory, CatalogEntryId, DeviceCategory, PresetSource, Services, Studio,
    TrackInputSource, TrackIoRoute, TrackOutputDest,
};
use purloom_app::{
    AppAction, PlaybackPort, PlaybackState, PlaybackStatus, ViewContext,
};
use purloom_audio_io::{
    atomic_write_stream_with, Dither, NoopWriteHook, OutputFormat, WavWriter,
};
use purloom_core::{
    hash_file, open_project, save_atomic, validate_project, Addr, AssetId, ChangeSet, Command,
    DeviceId, LoopRange, ParamKey, Project, SendTap, Tick, TrackId, TrackKind, PPQ,
};
use purloom_devices::factory::TEMPLATES;
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::ControlPhase;

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let path = base.join(format!(
            "m3-mdc-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let frames = (samples.len() / 2) as u64;
    atomic_write_stream_with(
        path,
        |out| {
            let mut writer = WavWriter::new(
                BufWriter::new(out),
                sample_rate,
                2,
                OutputFormat::Float32,
                Dither::None,
                frames,
            )
            .map_err(|e| std::io::Error::other(e.to_string()))?;
            writer
                .write_frames(samples)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            writer
                .finish()
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            Ok(())
        },
        &mut NoopWriteHook,
    )
    .unwrap();
}

#[test]
fn bs1770_loudness_k_weighting_true_peak_and_clip_latches_are_accurate() {
    let temp = TestDir::new("metering");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );

    // 1. Feed 1.0 s of -18 dBFS peak 1 kHz stereo sine at 48 kHz
    let sr = 48_000_u32;
    let amp_minus_18 = 10.0_f32.powf(-18.0 / 20.0);
    let mut sine_1k = Vec::with_capacity(sr as usize * 2);
    for i in 0..sr {
        let s = amp_minus_18 * (2.0 * std::f32::consts::PI * 1_000.0 * (i as f32) / (sr as f32)).sin();
        sine_1k.push(s);
        sine_1k.push(s);
    }
    studio.analyze_master_stereo_block(&sine_1k, sr);
    let m1 = studio.master_meter();
    assert!(
        (m1.momentary_lufs - (-18.0)).abs() < 0.6,
        "expected ~ -18.0 LUFS for -18 dBFS 1kHz stereo sine, got {}",
        m1.momentary_lufs
    );
    assert!(
        (m1.integrated_lufs - (-18.0)).abs() < 0.6,
        "expected ~ -18.0 integrated LUFS, got {}",
        m1.integrated_lufs
    );
    assert!(!m1.clip_l && !m1.clip_r);

    // 2. K-weighting shelf check: 4 kHz should measure higher LUFS than 100 Hz at equal amplitude
    studio.reset_integrated_loudness();
    let mut sine_100 = Vec::with_capacity(sr as usize * 2);
    let mut sine_4k = Vec::with_capacity(sr as usize * 2);
    for i in 0..sr {
        let t = (i as f32) / (sr as f32);
        let s100 = 0.25 * (2.0 * std::f32::consts::PI * 100.0 * t).sin();
        let s4k = 0.25 * (2.0 * std::f32::consts::PI * 4_000.0 * t).sin();
        sine_100.push(s100);
        sine_100.push(s100);
        sine_4k.push(s4k);
        sine_4k.push(s4k);
    }
    studio.analyze_master_stereo_block(&sine_100, sr);
    let lufs_100 = studio.master_meter().momentary_lufs;
    studio.analyze_master_stereo_block(&sine_4k, sr);
    let lufs_4k = studio.master_meter().momentary_lufs;
    assert!(
        lufs_4k > lufs_100 + 3.0,
        "expected K-weighting high-shelf boost at 4kHz ({lufs_4k}) vs 100Hz ({lufs_100})"
    );

    // 3. Inter-sample 4x True Peak > 0 dBTP when sample peaks stay < 1.0 (fs/4 pi/4-shifted sine @ 0.85)
    studio.clear_master_clip();
    let mut intersample = Vec::with_capacity(480 * 2);
    for i in 0..480 {
        let phase = std::f32::consts::FRAC_PI_4 + (i as f32) * std::f32::consts::FRAC_PI_2;
        let s = 0.85 * phase.sin(); // sample peaks <= 0.85 * 0.707 = 0.601? Wait: sin(pi/4 + k*pi/2) = +-0.7071
        let scaled = s * std::f32::consts::SQRT_2; // sample peak = 0.85 < 1.0, continuous peak = 0.85 * sqrt(2) = 1.202 > 1.0!
        intersample.push(scaled);
        intersample.push(scaled);
    }
    studio.analyze_master_stereo_block(&intersample, sr);
    let m_tp = studio.master_meter();
    assert!(
        m_tp.peak_l < 0.9,
        "sample peak should stay below 0.9, got {}",
        m_tp.peak_l
    );
    assert!(
        m_tp.true_peak_dbtp > 0.5,
        "4x True Peak must detect inter-sample overshoot > 0.5 dBTP, got {}",
        m_tp.true_peak_dbtp
    );
    assert!(
        m_tp.clip_l && m_tp.clip_r,
        "master clip flags must latch when true peak >= 1.0 (0 dBTP)"
    );

    // 4. Sample-peak clip latching + clear
    studio.clear_master_clip();
    studio.analyze_master_stereo_block(&[1.05, 0.2, 0.0, 0.0], sr);
    let m_clip = studio.master_meter();
    assert!(m_clip.clip_l);
    assert!(!m_clip.clip_r);
    studio.clear_master_clip();
    assert!(!studio.master_meter().clip_l);

    // 5. poll_meters hardening: 96 kHz (> 4800 frames/poll), loop wrap-around, stop & seek FIR flush
    #[derive(Clone)]
    struct MockState(Rc<RefCell<PlaybackStatus>>);
    struct MockPort(MockState);
    impl PlaybackPort for MockPort {
        fn play_from(&mut self, tick: Tick) {
            let mut s = self.0 .0.borrow_mut();
            s.playing = true;
            s.position = tick;
        }
        fn stop(&mut self) -> Tick {
            let mut s = self.0 .0.borrow_mut();
            s.playing = false;
            s.position
        }
        fn seek(&mut self, tick: Tick) {
            self.0 .0.borrow_mut().position = tick;
        }
        fn set_loop(&mut self, _range: Option<LoopRange>) {}
        fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}
        fn poll(&mut self) {}
        fn status(&mut self) -> PlaybackStatus {
            self.0 .0.borrow().clone()
        }
        fn take_peaks(&mut self) -> [f32; 2] {
            [0.0, 0.0]
        }
    }

    let rate_96k = 96_000_u32;
    let media_rel = "media/intersample_96k.wav";
    let media_abs = temp.0.join(media_rel);
    // 1.0 s at 96 kHz: first 0.5 s loud inter-sample signal (TP > 0 dBTP), second 0.5 s quiet 0.05 sine
    let mut wav_96k = Vec::with_capacity(rate_96k as usize * 2);
    for i in 0..rate_96k {
        let s = if i < rate_96k / 2 {
            let phase =
                std::f32::consts::FRAC_PI_4 + (i as f32) * std::f32::consts::FRAC_PI_2;
            0.85 * phase.sin() * std::f32::consts::SQRT_2
        } else {
            0.05 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (rate_96k as f32)).sin()
        };
        wav_96k.push(s);
        wav_96k.push(s);
    }
    write_wav(&media_abs, rate_96k, &wav_96k);
    let content_hash = hash_file(&media_abs).unwrap();

    let track_id = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "PollMeters96k".to_owned(),
            })
            .changes
            .created[0],
    );
    let asset_id = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: media_rel.to_owned(),
                content_hash,
                channels: 2,
                sample_rate: rate_96k,
                frames: i64::from(rate_96k),
            })
            .changes
            .created[0],
    );
    assert!(
        studio
            .commit(Command::AddClip {
                track: track_id,
                asset: asset_id,
                start: Tick(0),
                source_offset: 0,
                source_frames: i64::from(rate_96k),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetLoopRange(Some(LoopRange {
                start: Tick(0),
                end: Tick(PPQ),
            })))
            .changed
    );
    let ctx = ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        width_px: 1_000.0,
        grid: GridMode::DEFAULT,
        mac: false,
    };
    let _ = studio.perform(AppAction::ToggleLoop, ctx);
    assert!(studio.editor().loop_enabled());

    let mock_state = MockState(Rc::new(RefCell::new(PlaybackStatus {
        state: PlaybackState::Running,
        rate: Some(rate_96k),
        buffer_frames: Some(512),
        muted: true,
        cpu_pct: 0.0,
        latency_ms: 0.0,
        playing: true,
        position: Tick(0),
        compiling: false,
        deadline_misses: 0,
        late_callbacks: 0,
        max_callback_ns: 0,
        notices: Vec::new(),
        banner: None,
    })));
    studio.attach_playback(Box::new(MockPort(mock_state.clone())));

    // Advance 240 ticks (0.125 s @ 120 BPM = 12,000 frames @ 96 kHz, > 4,800 cap)
    studio.poll(0.0);
    mock_state.0.borrow_mut().position = Tick(240);
    studio.poll(0.1);
    let m_96k = studio.master_meter();
    assert!(
        m_96k.true_peak_dbtp > 0.5 && m_96k.clip_l && m_96k.clip_r,
        "96kHz poll_meters must render >4800 frames cleanly without drift: {m_96k:?}"
    );
    assert!(m_96k.peak_l > 0.5);

    // Loop wrap-around inside [0, 960): jump from Tick(900) to Tick(40)
    studio.clear_master_clip();
    mock_state.0.borrow_mut().position = Tick(900);
    studio.poll(0.2);
    studio.clear_master_clip();
    mock_state.0.borrow_mut().position = Tick(40);
    studio.poll(0.3);
    let m_wrap = studio.master_meter();
    assert!(
        m_wrap.true_peak_dbtp > 0.5 && m_wrap.peak_l > 0.5,
        "loop wrap-around must render wrapped audio instead of skipping: {m_wrap:?}"
    );

    // Stop preserves true_peak_dbtp while flushing FIR history
    mock_state.0.borrow_mut().playing = false;
    studio.poll(0.5);
    let m_stop = studio.master_meter();
    assert!(
        m_stop.true_peak_dbtp > 0.5,
        "stop must preserve true_peak_dbtp, got {}",
        m_stop.true_peak_dbtp
    );

    // True seek discontinuity (outside loop): disable loop, resume in loud [0, PPQ) region, jump far forward, decay runs & FIR clears
    let _ = studio.perform(AppAction::ToggleLoop, ctx);
    {
        let mut s = mock_state.0.borrow_mut();
        s.playing = true;
        s.position = Tick(100);
    }
    studio.poll(0.6);
    {
        let mut s = mock_state.0.borrow_mut();
        s.position = Tick(200);
    }
    studio.poll(0.7);
    let before_seek_peak = studio.master_meter().peak_l;
    assert!(before_seek_peak > 0.5);
    mock_state.0.borrow_mut().position = Tick(PPQ * 10);
    studio.poll(0.8);
    let m_seek = studio.master_meter();
    assert!(
        m_seek.peak_l < before_seek_peak,
        "true seek discontinuity must still run ballistic decay (before={before_seek_peak}, after={})",
        m_seek.peak_l
    );
    assert!(
        m_seek.true_peak_dbtp > 0.5,
        "true seek discontinuity must preserve max true_peak_dbtp, got {}",
        m_seek.true_peak_dbtp
    );
}

#[test]
fn all_14_factory_devices_rich_specs_mod_routes_and_presets_work() {
    let temp = TestDir::new("devices");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );

    for tpl in TEMPLATES {
        let track = TrackId(
            studio
                .commit(Command::AddTrack {
                    name: tpl.kind.to_owned(),
                })
                .changes
                .created[0],
        );
        let applied = studio.insert_factory_device(tpl.kind, track, None);
        assert!(applied.changed, "failed to insert {}", tpl.kind);
        let specs = studio.track_devices_rich(track);
        assert_eq!(specs.len(), 1);
        let spec = &specs[0];
        assert_eq!(spec.kind, tpl.kind);
        assert!(!spec.name.is_empty());
        assert!(!spec.short_tag.is_empty());
        assert!(!spec.params.is_empty(), "{} has no rich params", tpl.kind);
        for p in &spec.params {
            assert!(!p.formatted.is_empty(), "{} param {} empty format", tpl.kind, p.key);
        }

        if tpl.kind == "purloom.delay" {
            assert!(
                spec.params.len() >= 9,
                "purloom.delay must expose ALL >=9 params without 8-param truncation, got {}",
                spec.params.len()
            );
            assert!(spec.params.iter().any(|p| p.unit_symbol == "BPM"));
        }

        if tpl.kind == "purloom.mod-matrix-voice" {
            assert!(
                !spec.mod_routes.is_empty(),
                "mod-matrix-voice must report mod routes"
            );
            assert!(
                spec.params.iter().any(|p| p.mod_range > 0.0),
                "mod-matrix-voice must compute non-zero mod_range from wires"
            );
        }

        let presets = studio.list_device_presets(spec.id);
        assert!(
            presets.len() >= 4,
            "{} expected >= 4 presets, got {}",
            tpl.kind,
            presets.len()
        );
    }

    // Exercise set_device_param_by_key, mod route CRUD, preset load & save user preset
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "ModTest".to_owned(),
            })
            .changes
            .created[0],
    );
    studio.insert_factory_device("purloom.mod-matrix-voice", track, None);
    let dev_id = studio.project().track(track).unwrap().devices[0].id;
    let rich = studio.device_rich_spec(dev_id).unwrap();
    assert_eq!(rich.category, DeviceCategory::Instrument);

    let presets = studio.list_device_presets(dev_id);
    let target_preset = presets
        .iter()
        .find(|p| p.name != "Init" && p.source == PresetSource::Factory)
        .expect("non-Init factory preset");
    assert!(studio.load_device_preset_ref(track, dev_id, target_preset).changed);
    assert_eq!(
        studio.device_rich_spec(dev_id).unwrap().active_preset.as_deref(),
        Some(target_preset.name.as_str())
    );

    // Manual param tweak clears active preset label
    assert!(studio.set_device_param_by_key(dev_id, "cutoff", 0.25).changed);
    assert_eq!(studio.device_rich_spec(dev_id).unwrap().active_preset, None);

    // Load preset again, then edit_device_param clears active_preset and undo/redo keeps it clean
    assert!(studio.load_device_preset_ref(track, dev_id, target_preset).changed);
    assert_eq!(
        studio.device_rich_spec(dev_id).unwrap().active_preset.as_deref(),
        Some(target_preset.name.as_str())
    );
    let edit_addr = Addr {
        device: dev_id,
        key: ParamKey::new("cutoff").unwrap(),
    };
    assert!(!studio
        .edit_device_param(edit_addr.clone(), ControlPhase::Begin, 0.35)
        .changed);
    assert_eq!(
        studio.device_rich_spec(dev_id).unwrap().active_preset.as_deref(),
        Some(target_preset.name.as_str())
    );
    assert!(studio
        .edit_device_param(edit_addr.clone(), ControlPhase::Update, 0.35)
        .changed);
    assert_eq!(studio.device_rich_spec(dev_id).unwrap().active_preset, None);
    assert!(!studio
        .edit_device_param(edit_addr.clone(), ControlPhase::End, 0.35)
        .changed);
    assert_eq!(studio.device_rich_spec(dev_id).unwrap().active_preset, None);

    // Begin -> End directly mutating cleanly also clears active_preset on End
    assert!(studio.load_device_preset_ref(track, dev_id, target_preset).changed);
    assert!(!studio
        .edit_device_param(edit_addr.clone(), ControlPhase::Begin, 0.41)
        .changed);
    assert!(studio
        .edit_device_param(edit_addr, ControlPhase::End, 0.41)
        .changed);
    assert_eq!(studio.device_rich_spec(dev_id).unwrap().active_preset, None);

    // Reload preset, then undo must clear active_preset (not leave stale label)
    assert!(studio.load_device_preset_ref(track, dev_id, target_preset).changed);
    assert!(studio.undo().changed);
    assert_eq!(studio.device_rich_spec(dev_id).unwrap().active_preset, None);
    assert!(studio.redo().changed);
    assert_eq!(studio.device_rich_spec(dev_id).unwrap().active_preset, None);

    // Foreign node_id.key must be rejected by set_device_param_by_key
    let other_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "OtherDevTrack".to_owned(),
            })
            .changes
            .created[0],
    );
    studio.insert_factory_device("purloom.delay", other_track, None);
    let foreign_dev = studio.project().track(other_track).unwrap().devices[0].id;
    let foreign_leaf = studio.device_rich_spec(foreign_dev).unwrap().params[0].target_device;
    let foreign_key = studio.device_rich_spec(foreign_dev).unwrap().params[0]
        .target_key
        .clone();
    let foreign_qualified = format!("{}.{}", foreign_leaf.0, foreign_key);
    let bad_foreign = studio.set_device_param_by_key(dev_id, &foreign_qualified, 0.9);
    assert!(
        !bad_foreign.changed,
        "set_device_param_by_key must reject foreign nid.raw_key from another device"
    );

    // Save user preset and verify it shows up in list_device_presets
    let user_ref = studio
        .save_user_device_preset(track, dev_id, "Custom Acid", vec!["bass".to_owned()])
        .expect("save user preset");
    let after_save = studio.list_device_presets(dev_id);
    assert!(after_save.iter().any(|p| p.name == "Custom Acid" && matches!(p.source, PresetSource::User(_))));
    assert!(studio.load_device_preset_ref(track, dev_id, &user_ref).changed);

    // Mod route CRUD on suite
    let existing_routes = studio.device_mod_routes(dev_id);
    let wire_id = existing_routes[0].wire_id;
    let orig_amt = existing_routes[0].amount;
    assert!(studio.set_mod_route_amount(wire_id, 0.85).changed);
    assert!((studio.device_mod_routes(dev_id)[0].amount - 0.85).abs() < 1e-6);
    assert!(studio.remove_mod_route(wire_id).changed);
    assert_eq!(studio.device_mod_routes(dev_id).len(), existing_routes.len() - 1);
    assert!(studio.undo().changed);
    assert_eq!(studio.device_mod_routes(dev_id).len(), existing_routes.len());
    assert!(studio.undo().changed);
    assert!((studio.device_mod_routes(dev_id)[0].amount - orig_amt).abs() < 1e-6);

    // Add mod route between nodes inside suite (connect math/lfo source to lowpass "q")
    let cutoff_route = existing_routes
        .iter()
        .find(|r| r.target_key == "cutoff")
        .expect("cutoff mod route");
    let src_node: DeviceId = cutoff_route.source_device;
    let dst_node: DeviceId = cutoff_route.target_device;
    assert!(
        studio
            .add_mod_route(dev_id, src_node, &cutoff_route.source_key, dst_node, "q", 0.33)
            .changed
    );
    assert!(studio
        .device_mod_routes(dev_id)
        .iter()
        .any(|r| r.target_key == "q" && (r.amount - 0.33).abs() < 1e-6));
}

#[test]
fn separated_catalog_and_track_io_plus_add_send_work_and_persist() {
    let temp = TestDir::new("catalog-routing");
    let sample_dir = temp.0.join("Samples");
    write_wav(&sample_dir.join("snare.wav"), 48_000, &[0.5, 0.5, -0.5, -0.5]);

    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    studio.add_library_root(&sample_dir);

    let insts = studio.catalog_entries("", CatalogCategory::Instruments);
    let fxs = studio.catalog_entries("", CatalogCategory::Effects);
    let mods = studio.catalog_entries("", CatalogCategory::Modulators);
    let presets = studio.catalog_entries("", CatalogCategory::Presets);
    let samples = studio.catalog_entries("", CatalogCategory::Samples);
    // Add a .dawproject file to verify CatalogCategory::Files surfaces non-sample files
    fs::write(sample_dir.join("demo.dawproject"), b"<Project/>").unwrap();
    studio.refresh_library();
    let files = studio.catalog_entries("", CatalogCategory::Files);

    assert!(!insts.is_empty());
    assert!(!fxs.is_empty());
    assert!(!mods.is_empty());
    assert!(presets.len() >= 14 * 4);
    assert!(samples.iter().any(|s| s.name.contains("snare")));
    assert!(
        files.iter().any(|f| matches!(&f.id, CatalogEntryId::ProjectFile(_)) && f.name.contains("demo")),
        "CatalogCategory::Files must include non-sample project files"
    );
    assert!(insts
        .iter()
        .all(|e| e.category == CatalogCategory::Instruments));
    assert!(fxs.iter().all(|e| e.category == CatalogCategory::Effects));

    // Create Group + Audio track and insert a FactoryPreset catalog entry
    let group_id = TrackId(
        studio
            .add_track_with_kind("Drums Bus".to_owned(), TrackKind::Group, None)
            .changes
            .created[0],
    );
    let track_id = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Snare".to_owned(),
            })
            .changes
            .created[0],
    );

    let (preset_entry, expected_preset_name) = presets
        .iter()
        .find_map(|e| match &e.id {
            CatalogEntryId::FactoryPreset {
                device_kind,
                preset_name,
            } if device_kind == "purloom.compressor" && preset_name != "Init" => {
                Some((e, preset_name.clone()))
            }
            _ => None,
        })
        .expect("non-Init purloom.compressor FactoryPreset");
    let expected_params =
        purloom_devices::resolve_preset_params("purloom.compressor", &expected_preset_name)
            .expect("resolve compressor preset params");
    let init_params = purloom_devices::resolve_preset_params("purloom.compressor", "Init")
        .expect("resolve compressor Init params");
    assert!(studio.insert_catalog_entry(&preset_entry.id, track_id, Tick(0)).changed);
    let comp_specs = studio.track_devices_rich(track_id);
    assert_eq!(comp_specs.len(), 1);
    assert_eq!(
        comp_specs[0].active_preset.as_deref(),
        Some(expected_preset_name.as_str())
    );
    let mut saw_non_default_param = false;
    for (key, expected_val) in &expected_params {
        let param = comp_specs[0]
            .params
            .iter()
            .find(|p| p.key == *key)
            .unwrap_or_else(|| panic!("missing param {key}"));
        assert!(
            (param.value - *expected_val).abs() < 1e-5,
            "param {key}: expected {expected_val}, got {}",
            param.value
        );
        if let Some(init_val) = init_params.get(key) {
            if (*expected_val - *init_val).abs() > 1e-4 {
                saw_non_default_param = true;
            }
        }
    }
    assert!(
        saw_non_default_param,
        "selected non-Init compressor preset must differ from Init defaults"
    );
    // Single undo removes the inserted device+preset atomically!
    assert!(studio.undo().changed);
    assert_eq!(
        studio.project().track(track_id).unwrap().devices.len(),
        0,
        "1x undo after insert_catalog_entry(FactoryPreset) must remove inserted device completely"
    );
    assert!(studio.redo().changed);
    let restored_specs = studio.track_devices_rich(track_id);
    assert_eq!(restored_specs.len(), 1);
    for (key, expected_val) in &expected_params {
        let param = restored_specs[0]
            .params
            .iter()
            .find(|p| p.key == *key)
            .unwrap();
        assert!((param.value - *expected_val).abs() < 1e-5);
    }

    // Failed/malformed UserPreset must not mutate project state or leave a dangling device
    let bad_user_preset = temp.0.join("broken.purloom-preset");
    fs::write(&bad_user_preset, b"{ not valid json").unwrap();
    let bad_insert = studio.insert_catalog_entry(
        &CatalogEntryId::UserPreset {
            path: bad_user_preset,
            device_kind: "purloom.compressor".to_owned(),
        },
        track_id,
        Tick(0),
    );
    assert!(!bad_insert.changed);
    assert_eq!(studio.project().track(track_id).unwrap().devices.len(), 1);

    // Valid UserPreset inserts atomically and removes in 1x undo
    let comp_id = studio.project().track(track_id).unwrap().devices[0].id;
    let saved_user_preset = studio
        .save_user_device_preset(track_id, comp_id, "Snap Comp", Vec::new())
        .unwrap();
    let user_path = match saved_user_preset.source {
        PresetSource::User(p) => p,
        PresetSource::Factory => panic!("expected user preset"),
    };
    assert!(
        studio
            .insert_catalog_entry(
                &CatalogEntryId::UserPreset {
                    path: user_path.clone(),
                    device_kind: "purloom.compressor".to_owned(),
                },
                track_id,
                Tick(0),
            )
            .changed
    );
    assert_eq!(studio.project().track(track_id).unwrap().devices.len(), 2);
    assert!(studio.undo().changed);
    assert_eq!(studio.project().track(track_id).unwrap().devices.len(), 1);

    // UserPreset with empty device_kind falls back to validated JSON preset.device_kind and reverts in 1x undo()
    assert!(
        studio
            .insert_catalog_entry(
                &CatalogEntryId::UserPreset {
                    path: user_path.clone(),
                    device_kind: String::new(),
                },
                track_id,
                Tick(0),
            )
            .changed
    );
    let inserted_user_specs = studio.track_devices_rich(track_id);
    assert_eq!(inserted_user_specs.len(), 2);
    assert_eq!(inserted_user_specs[1].kind, "purloom.compressor");
    assert_eq!(
        inserted_user_specs[1].active_preset.as_deref(),
        Some("Snap Comp")
    );
    assert!(studio.undo().changed);
    assert_eq!(studio.project().track(track_id).unwrap().devices.len(), 1);

    // UserPreset JSON with unknown device_kind must be rejected cleanly
    let raw_user_json = fs::read_to_string(&user_path).unwrap();
    let unknown_kind_path = temp.0.join("unknown-kind.purloom-preset");
    fs::write(
        &unknown_kind_path,
        raw_user_json.replace("purloom.compressor", "purloom.unknown-device-kind"),
    )
    .unwrap();
    let unknown_insert = studio.insert_catalog_entry(
        &CatalogEntryId::UserPreset {
            path: unknown_kind_path,
            device_kind: String::new(),
        },
        track_id,
        Tick(0),
    );
    assert!(!unknown_insert.changed);
    assert_eq!(studio.project().track(track_id).unwrap().devices.len(), 1);

    // Track I/O routing + parent_group sync + cycle prevention
    let outputs = studio.available_output_targets(track_id);
    assert!(outputs
        .iter()
        .any(|o| o.dest == TrackOutputDest::Track(group_id)));

    let route = TrackIoRoute {
        input: TrackInputSource::StereoAudio { pair: 0 },
        output: TrackOutputDest::Track(group_id),
        sidechain_source: None,
    };
    assert!(studio.set_track_io(track_id, route).changed);
    assert_eq!(studio.track_parent_group(track_id), Some(group_id));
    assert_eq!(studio.track_io(track_id), route);

    // add_send(track_id, None) auto-creates Return A on 1st call and Return B on 2nd call
    assert!(studio.available_send_targets(track_id).is_empty());
    assert!(studio.add_send(track_id, None).changed);
    let sends = studio.track_sends(track_id);
    assert_eq!(sends.len(), 1);
    let return_targets = studio.available_send_targets(track_id);
    assert_eq!(return_targets.len(), 1);
    assert_eq!(sends[0].target, return_targets[0].0);

    assert!(studio.add_send(track_id, None).changed);
    let sends2 = studio.track_sends(track_id);
    assert_eq!(sends2.len(), 2);
    assert_ne!(sends2[0].target, sends2[1].target);
    let return_targets2 = studio.available_send_targets(track_id);
    assert_eq!(return_targets2.len(), 2);
    validate_project(studio.project()).unwrap();

    // Undo/redo 2nd add_send cleanly
    assert!(studio.undo().changed);
    assert_eq!(studio.track_sends(track_id).len(), 1);
    assert_eq!(studio.available_send_targets(track_id).len(), 1);
    assert!(studio.redo().changed);
    assert_eq!(studio.track_sends(track_id).len(), 2);
    assert_eq!(studio.available_send_targets(track_id).len(), 2);
    assert!(studio.remove_send(track_id, 1).changed);
    assert_eq!(studio.track_sends(track_id).len(), 1);

    assert!(studio.set_send_gain(track_id, 0, 0.75).changed);
    assert!(studio.set_send_tap(track_id, 0, SendTap::PreFader).changed);
    assert!(studio.set_send_enabled(track_id, 0, false).changed);
    let updated_send = studio.track_sends(track_id)[0];
    assert_eq!(updated_send.gain, 0.75);
    assert_eq!(updated_send.tap, SendTap::PreFader);
    assert!(!updated_send.enabled);

    // Save and reload v11 to confirm TrackIoRoute persists
    let file = temp.0.join("project.purloom");
    save_atomic(studio.project(), &file).unwrap();
    let reopened = open_project(&file).unwrap().project;
    validate_project(&reopened).unwrap();
    assert_eq!(reopened.track_io_route(track_id), Some(&route));

    assert!(studio.remove_send(track_id, 0).changed);
    assert!(studio.track_sends(track_id).is_empty());

    // Keep unused warning away for Tick::ZERO/PPQ
    let _ = Tick(PPQ);
}

#[test]
fn poll_meters_stop_resume_and_short_forward_seek_do_not_replay_stale_audio() {
    #[derive(Clone)]
    struct MockState(Rc<RefCell<PlaybackStatus>>);
    struct MockPort(MockState);
    impl PlaybackPort for MockPort {
        fn play_from(&mut self, tick: Tick) {
            let mut s = self.0 .0.borrow_mut();
            s.playing = true;
            s.position = tick;
        }
        fn stop(&mut self) -> Tick {
            let mut s = self.0 .0.borrow_mut();
            s.playing = false;
            s.position
        }
        fn seek(&mut self, tick: Tick) {
            self.0 .0.borrow_mut().position = tick;
        }
        fn set_loop(&mut self, _range: Option<LoopRange>) {}
        fn project_changed(&mut self, _project: &Project, _changes: &ChangeSet) {}
        fn poll(&mut self) {}
        fn status(&mut self) -> PlaybackStatus {
            self.0 .0.borrow().clone()
        }
        fn take_peaks(&mut self) -> [f32; 2] {
            [0.0, 0.0]
        }
    }

    let temp = TestDir::new("poll-seek-regression");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );

    let rate_96k = 96_000_u32;
    let loud_rel = "media/loud_96k.wav";
    let quiet_rel = "media/quiet_96k.wav";
    let loud_abs = temp.0.join(loud_rel);
    let quiet_abs = temp.0.join(quiet_rel);

    // 1.0 s loud inter-sample clipping WAV (0.85 fs/4 pi/4-shifted sine -> TP > 1.0 dBTP)
    let mut loud_samples = Vec::with_capacity(rate_96k as usize * 2);
    for i in 0..rate_96k {
        let phase = std::f32::consts::FRAC_PI_4 + (i as f32) * std::f32::consts::FRAC_PI_2;
        let s = 0.85 * phase.sin() * std::f32::consts::SQRT_2;
        loud_samples.push(s);
        loud_samples.push(s);
    }
    write_wav(&loud_abs, rate_96k, &loud_samples);
    let loud_hash = hash_file(&loud_abs).unwrap();

    // 1.0 s quiet 0.05 sine WAV (true peak < -20 dBTP)
    let mut quiet_samples = Vec::with_capacity(rate_96k as usize * 2);
    for i in 0..rate_96k {
        let s = 0.05 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (rate_96k as f32)).sin();
        quiet_samples.push(s);
        quiet_samples.push(s);
    }
    write_wav(&quiet_abs, rate_96k, &quiet_samples);
    let quiet_hash = hash_file(&quiet_abs).unwrap();

    let track_id = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "M".to_owned(),
            })
            .changes
            .created[0],
    );
    let loud_asset = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: loud_rel.to_owned(),
                content_hash: loud_hash,
                channels: 2,
                sample_rate: rate_96k,
                frames: i64::from(rate_96k),
            })
            .changes
            .created[0],
    );
    let quiet_asset = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: quiet_rel.to_owned(),
                content_hash: quiet_hash,
                channels: 2,
                sample_rate: rate_96k,
                frames: i64::from(rate_96k),
            })
            .changes
            .created[0],
    );
    // [0, PPQ*2) = 1.0s loud, [PPQ*2, PPQ*4) = 1.0s quiet at 120 BPM
    assert!(
        studio
            .commit(Command::AddClip {
                track: track_id,
                asset: loud_asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: i64::from(rate_96k),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::AddClip {
                track: track_id,
                asset: quiet_asset,
                start: Tick(PPQ * 2),
                source_offset: 0,
                source_frames: i64::from(rate_96k),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetLoopRange(Some(LoopRange {
                start: Tick(0),
                end: Tick(PPQ * 4),
            })))
            .changed
    );

    let mock_state = MockState(Rc::new(RefCell::new(PlaybackStatus {
        state: PlaybackState::Running,
        rate: Some(rate_96k),
        buffer_frames: Some(512),
        muted: true,
        cpu_pct: 0.0,
        latency_ms: 0.0,
        playing: true,
        position: Tick(0),
        compiling: false,
        deadline_misses: 0,
        late_callbacks: 0,
        max_callback_ns: 0,
        notices: Vec::new(),
        banner: None,
    })));
    studio.attach_playback(Box::new(MockPort(mock_state.clone())));

    // 1. Probe 2.4: Play in loud clip -> Stop -> clear_master_clip() -> +1.0s forward seek -> Play
    studio.poll(0.0);
    mock_state.0.borrow_mut().position = Tick(288);
    studio.poll(0.15);
    let m_loud = studio.master_meter();
    assert!(
        m_loud.clip_l && m_loud.clip_r && m_loud.true_peak_dbtp > 1.0,
        "expected loud clip before stop: {m_loud:?}"
    );

    {
        let mut s = mock_state.0.borrow_mut();
        s.playing = false;
        s.position = Tick(40);
    }
    studio.poll(0.30);
    studio.clear_master_clip();
    assert!(!studio.master_meter().clip_l && !studio.master_meter().clip_r);

    {
        let mut s = mock_state.0.borrow_mut();
        s.playing = true;
        s.position = Tick(PPQ * 2);
    }
    studio.poll(0.55);
    mock_state.0.borrow_mut().position = Tick(PPQ * 2 + 288);
    studio.poll(0.70);
    let m_resume_quiet = studio.master_meter();
    assert!(
        !m_resume_quiet.clip_l && !m_resume_quiet.clip_r && m_resume_quiet.true_peak_dbtp < -20.0,
        "stop -> clear_master_clip -> +1.0s seek -> play must not replay pre-stop loud audio: {m_resume_quiet:?}"
    );

    // 2. Probe 2.4b (loop disabled): while playing in loud [0, PPQ*2), seek +1.0s forward to quiet [PPQ*2, PPQ*4)
    mock_state.0.borrow_mut().position = Tick(0);
    studio.poll(0.85);
    mock_state.0.borrow_mut().position = Tick(100);
    studio.poll(1.00);
    assert!(studio.master_meter().clip_l && studio.master_meter().clip_r);

    studio.clear_master_clip();
    mock_state.0.borrow_mut().position = Tick(PPQ * 2);
    studio.poll(1.15);
    mock_state.0.borrow_mut().position = Tick(PPQ * 2 + 288);
    studio.poll(1.30);
    let m_play_seek_quiet = studio.master_meter();
    assert!(
        !m_play_seek_quiet.clip_l
            && !m_play_seek_quiet.clip_r
            && m_play_seek_quiet.true_peak_dbtp < -20.0,
        "playing +1.0s forward seek must seek immediately to quiet clip: {m_play_seek_quiet:?}"
    );

    // 3. Inside-loop forward seek (+1.0s <= 2.0s inside active loop [0, PPQ*4))
    let ctx = ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        width_px: 1_000.0,
        grid: GridMode::DEFAULT,
        mac: false,
    };
    let _ = studio.perform(AppAction::ToggleLoop, ctx);
    assert!(studio.editor().loop_enabled());

    mock_state.0.borrow_mut().position = Tick(0);
    studio.poll(1.45);
    mock_state.0.borrow_mut().position = Tick(100);
    studio.poll(1.60);
    assert!(studio.master_meter().clip_l && studio.master_meter().clip_r);

    studio.clear_master_clip();
    mock_state.0.borrow_mut().position = Tick(PPQ * 2);
    studio.poll(1.75);
    mock_state.0.borrow_mut().position = Tick(PPQ * 2 + 288);
    studio.poll(1.90);
    let m_loop_seek_quiet = studio.master_meter();
    assert!(
        !m_loop_seek_quiet.clip_l
            && !m_loop_seek_quiet.clip_r
            && m_loop_seek_quiet.true_peak_dbtp < -20.0,
        "inside-loop +1.0s forward seek must seek immediately to quiet clip: {m_loop_seek_quiet:?}"
    );
}
