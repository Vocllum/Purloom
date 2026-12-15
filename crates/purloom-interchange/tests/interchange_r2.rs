use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_interchange::xml::parse_xml;
use purloom_interchange::zip_container::{
    read_zip_entries, write_zip_entries, ZipLimits, ZipMethod,
};
use purloom_interchange::{
    export_dawproject_bytes, export_dawproject_file, export_smf, export_ump_midi1,
    export_ump_midi2, import_dawproject_bytes, import_dawproject_bytes_with_resolver,
    import_dawproject_file, import_smf, import_ump_bytes, import_ump_events, import_ump_words,
    smf_cache_key, ump_word_count, AllowListPluginResolver, AmbientTempoCacheKey, AssetIr,
    AudioClipIr, AutomationCurveShape, AutomationLaneIr, AutomationPointIr, AutomationTargetIr,
    AutomationTargetKind, ChannelIr, ClipContent, ClipIr, ClipLinkId, DanglingNotePolicy, DeviceIr,
    InterchangeError, InterchangeProject, LossDomain, LossSeverity, Meter, MilliBpm,
    MissingPluginPlaceholder, NoteExpressionKind, NoteExpressionLane, NoteExpressionPoint, NoteIr,
    OverlapPolicy, Pitch7_9, PluginFormat, PluginParamBinding, RawMidiKind, SmfExportOptions,
    SmfImportOptions, SmfType2Policy, TempoPoint, Tick, TimeSigPoint, TimeUnit, TimebasePolicy,
    TrackIr, TrackKind, UmpEvent, WarpMarkerIr, ZeroLengthPolicy, PPQ,
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "purloom_interchange_{label}_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn push_vlq(mut v: u32, out: &mut Vec<u8>) {
    let mut buf = [0u8; 4];
    let mut idx = 0usize;
    buf[idx] = (v & 0x7F) as u8;
    idx += 1;
    v >>= 7;
    while v > 0 {
        buf[idx] = ((v & 0x7F) as u8) | 0x80;
        idx += 1;
        v >>= 7;
    }
    for i in (0..idx).rev() {
        out.push(buf[i]);
    }
}

fn build_smf(format: u16, division: i16, tracks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&format.to_be_bytes());
    out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    out.extend_from_slice(&division.to_be_bytes());
    for trk in tracks {
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&(trk.len() as u32).to_be_bytes());
        out.extend_from_slice(trk);
    }
    out
}

#[test]
fn interchange_dawproject_ump_smf_loss() {
    // (a) .dawproject with ../ traversal rejected; missing CLAP plugin preserved as MissingPluginPlaceholder + LossItem;
    // linked clip preserves ClipLinkId across roundtrip.
    let traversal_zip =
        write_malicious_raw_zip("../evil.xml", b"<Project version=\"1.0\"/>", 0o100_644);
    let err = import_dawproject_bytes(&traversal_zip).expect_err("traversal must fail");
    assert!(matches!(err, InterchangeError::ZipSecurity(_)));

    let plugin_blob = b"CLAP_OPAQUE_STATE_BYTES_V1_0123456789ABCDEF".to_vec();
    let expected_blake3 = *blake3::hash(&plugin_blob).as_bytes();
    let project_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project version="1.0">
  <Application name="TestDAW" version="1.0"/>
  <Transport>
    <Tempo value="128.0"/>
    <TimeSignature numerator="4" denominator="4"/>
  </Transport>
  <Structure>
    <Track id="trk1" name="Lead" contentType="notes">
      <Channel id="ch1" role="regular">
        <Volume value="0.85"/>
        <Devices>
          <ClapPlugin id="plug1" pluginID="com.example.synth" deviceName="Example Synth" deviceVendor="Example" deviceVersion="1.2" enabled="true">
            <State path="plugins/plug1.state"/>
            <Parameters>
              <RealParameter id="p_cutoff" name="Cutoff" value="0.42" min="0.0" max="1.0" unit="norm"/>
            </Parameters>
          </ClapPlugin>
        </Devices>
      </Channel>
    </Track>
  </Structure>
  <Arrangement>
    <Lanes track="trk1">
      <Clips>
        <Clip id="clip_orig" name="Motif" time="0.0" duration="4.0">
          <Notes>
            <Note id="n1" time="0.0" duration="1.0" key="60" vel="0.75" rel="0.25"/>
          </Notes>
        </Clip>
        <Clip id="clip_alias" name="Motif Copy" time="4.0" duration="4.0" reference="clip_orig"/>
      </Clips>
      <Points id="lane1">
        <Target parameter="p_cutoff"/>
        <RealPoint time="0.0" value="0.25" interpolation="linear"/>
        <RealPoint time="2.0" value="0.90" interpolation="hold"/>
      </Points>
    </Lanes>
  </Arrangement>
</Project>"#;
    let valid_zip = write_zip_entries(
        [
            ("project.xml", project_xml.as_bytes()),
            ("plugins/plug1.state", plugin_blob.as_slice()),
        ],
        ZipMethod::Deflate,
    )
    .expect("write valid dawproject");

    let (imported, daw_report) = import_dawproject_bytes(&valid_zip).expect("import dawproject");
    assert!(daw_report.has_warnings());
    assert!(daw_report
        .items_in_domain(LossDomain::PluginState)
        .iter()
        .any(|i| i.severity == LossSeverity::Warning));

    let trk = &imported.tracks[0];
    assert_eq!(trk.devices.len(), 1);
    match &trk.devices[0] {
        DeviceIr::MissingPlugin(mp) => {
            assert_eq!(mp.format, PluginFormat::Clap);
            assert_eq!(mp.plugin_id, "com.example.synth");
            assert_eq!(mp.state_blake3, expected_blake3);
            assert_eq!(mp.opaque_state, plugin_blob);
            assert!(mp.verify_state_integrity());
            assert_eq!(mp.param_bindings.len(), 1);
            assert_eq!(mp.param_bindings[0].id, "p_cutoff");
        }
        other => panic!("expected MissingPluginPlaceholder, got {other:?}"),
    }
    assert_eq!(trk.clips.len(), 2);
    assert!(trk.clips[0].link_id.is_some());
    assert_eq!(trk.clips[0].link_id, trk.clips[1].link_id);
    assert_eq!(trk.clips[1].reference_clip_id.as_deref(), Some("clip_orig"));

    // Roundtrip back to DAWproject and verify BLAKE3 + linked clip reference preserved
    let (reexported, _) = export_dawproject_bytes(&imported).expect("reexport dawproject");
    let (reimported, _) = import_dawproject_bytes(&reexported).expect("reimport dawproject");
    match &reimported.tracks[0].devices[0] {
        DeviceIr::MissingPlugin(mp) => {
            assert_eq!(mp.state_blake3, expected_blake3);
            assert_eq!(mp.opaque_state, plugin_blob);
        }
        other => panic!("expected MissingPluginPlaceholder on roundtrip, got {other:?}"),
    }
    assert_eq!(
        reimported.tracks[0].clips[0].link_id,
        reimported.tracks[0].clips[1].link_id
    );

    // (b) MIDI 2.0 UMP 16-bit velocity + Pitch 7.9 + per-note pitch bend preserved cleanly
    let pitch = Pitch7_9::from_semitone_and_cents(60, 50.0);
    let mut note_on_w0 =
        (0x4u32 << 28) | (2u32 << 24) | (0x9u32 << 20) | (3u32 << 16) | (60u32 << 8) | 0x03;
    let note_on_w1 = (0xABCDu32 << 16) | u32::from(pitch.0);
    let pnb_w0 = (0x4u32 << 28) | (2u32 << 24) | (0x6u32 << 20) | (3u32 << 16) | (60u32 << 8);
    let pnb_w1 = 0xC000_0000u32;
    let note_off_w0 = (0x4u32 << 28) | (2u32 << 24) | (0x8u32 << 20) | (3u32 << 16) | (60u32 << 8);
    let note_off_w1 = 0x4321u32 << 16;
    let _ = &mut note_on_w0;

    let ump_events = vec![
        UmpEvent::new(Tick(0), vec![note_on_w0, note_on_w1]),
        UmpEvent::new(Tick(120), vec![pnb_w0, pnb_w1]),
        UmpEvent::new(Tick(480), vec![note_off_w0, note_off_w1]),
    ];
    let (ump_ir, ump_report) = import_ump_events(&ump_events).expect("import ump");
    assert!(ump_report.is_lossless());
    let u_note = match &ump_ir.tracks[0].clips[0].content {
        ClipContent::Notes { notes, .. } => &notes[0],
        _ => panic!("expected notes"),
    };
    assert_eq!(u_note.group, 2);
    assert_eq!(u_note.channel, 3);
    assert_eq!(u_note.velocity_u16, 0xABCD);
    assert_eq!(u_note.release_velocity_u16, 0x4321);
    assert_eq!(u_note.pitch_7_9, Some(pitch));
    assert_eq!(u_note.expression_lanes.len(), 1);
    assert_eq!(
        u_note.expression_lanes[0].kind,
        NoteExpressionKind::PerNotePitchBend
    );
    assert_eq!(u_note.expression_lanes[0].points[0].value_u32, 0xC000_0000);

    // (c) SMF Type 1 with overlapping, zero-length, dangling EOF notes + SMPTE division + cache key
    let mut smf_trk = Vec::new();
    // Overlapping key 60: on@0, on@120, off@360
    push_vlq(0, &mut smf_trk);
    smf_trk.extend_from_slice(&[0x90, 60, 100]);
    push_vlq(120, &mut smf_trk);
    smf_trk.extend_from_slice(&[0x90, 60, 90]);
    push_vlq(240, &mut smf_trk);
    smf_trk.extend_from_slice(&[0x80, 60, 40]);
    // Zero-length key 64: on@360, off@360
    push_vlq(0, &mut smf_trk);
    smf_trk.extend_from_slice(&[0x90, 64, 80]);
    push_vlq(0, &mut smf_trk);
    smf_trk.extend_from_slice(&[0x80, 64, 0]);
    // Dangling key 67: on@360, EndOfTrack@480 without NoteOff
    push_vlq(0, &mut smf_trk);
    smf_trk.extend_from_slice(&[0x90, 67, 110]);
    push_vlq(120, &mut smf_trk);
    smf_trk.extend_from_slice(&[0xFF, 0x2F, 0x00]);

    // SMPTE: -24 fps (0xE8) x 40 subframes (0x28) => 960 ticks/sec
    let smpte_div = i16::from_be_bytes([0xE8, 0x28]);
    let smf_bytes = build_smf(1, smpte_div, &[smf_trk]);

    let reject_res = import_smf(&smf_bytes, &SmfImportOptions::default());
    assert!(matches!(
        reject_res,
        Err(InterchangeError::SmpteRejected(_))
    ));

    let smpte_opts = SmfImportOptions {
        timebase_policy: TimebasePolicy::FixedBpm(120_000),
        overlap_policy: OverlapPolicy::ClosePriorAtTrigger,
        zero_length_policy: ZeroLengthPolicy::ClampToMinTick,
        dangling_note_policy: DanglingNotePolicy::CloseAtEndOfTrack,
        ..SmfImportOptions::default()
    };
    let (smf_ir, smf_report) = import_smf(&smf_bytes, &smpte_opts).expect("import smpte smf");
    assert!(smf_report.has_warnings());
    assert!(smf_report.has_approximations());
    let notes = match &smf_ir.tracks[0].clips[0].content {
        ClipContent::Notes { notes, .. } => notes,
        _ => panic!("expected notes"),
    };
    assert_eq!(notes.len(), 4);
    assert!(notes.iter().any(|n| n.key == 64 && n.length == Tick(1)));
    assert!(notes
        .iter()
        .any(|n| n.key == 67 && n.start == Tick(720) && n.length == Tick(240)));

    let key_120 = smf_cache_key(&smf_bytes, &smpte_opts);
    let mut opts_140 = smpte_opts.clone();
    opts_140.ambient_tempo = MilliBpm(140_000);
    let key_140 = smf_cache_key(&smf_bytes, &opts_140);
    let mut opts_policy_90 = smpte_opts.clone();
    opts_policy_90.timebase_policy = TimebasePolicy::FixedBpm(90_000);
    let key_90 = smf_cache_key(&smf_bytes, &opts_policy_90);
    assert_ne!(key_120, key_140);
    assert_ne!(key_120, key_90);
    assert_eq!(
        key_120,
        AmbientTempoCacheKey::compute(&smf_bytes, &smpte_opts.timebase_policy, MilliBpm(120_000))
    );
}

#[test]
fn zip_security_gate_rejects_traversal_rooted_drive_symlink_and_bombs() {
    for bad_name in [
        "../escape.xml",
        "sub/../../escape.xml",
        "/rooted/project.xml",
        "\\backslash\\project.xml",
        "C:drive.xml",
        "D:/drive.xml",
    ] {
        let zip = write_malicious_raw_zip(bad_name, b"x", 0o100_644);
        let err = read_zip_entries(&zip, &ZipLimits::default()).expect_err("must reject bad path");
        assert!(
            matches!(err, InterchangeError::ZipSecurity(_)),
            "expected ZipSecurity for {bad_name}, got {err:?}"
        );
    }

    let symlink_zip = write_malicious_raw_zip("project.xml", b"target", 0o120_777);
    let err =
        read_zip_entries(&symlink_zip, &ZipLimits::default()).expect_err("must reject symlink");
    assert!(matches!(err, InterchangeError::ZipSecurity(_)));

    // Zip bomb: 2 MiB of zeros deflated to tiny payload; enforce tight ratio/cap
    let zeros = vec![0u8; 2 * 1024 * 1024];
    let bomb_zip = write_zip_entries([("project.xml", zeros.as_slice())], ZipMethod::Deflate)
        .expect("build bomb zip");
    let tight_limits = ZipLimits {
        max_xml_entry_bytes: 256 * 1024,
        ..ZipLimits::default()
    };
    let err = read_zip_entries(&bomb_zip, &tight_limits).expect_err("must reject zip bomb");
    assert!(matches!(err, InterchangeError::ZipBomb(_)));

    // Ratio bomb even under high cap when compression ratio > 200:1 over 1 MiB floor
    let ratio_limits = ZipLimits {
        max_xml_entry_bytes: 16 * 1024 * 1024,
        max_total_uncompressed_bytes: 16 * 1024 * 1024,
        max_compression_ratio: 100,
        ratio_check_floor_bytes: 512 * 1024,
        ..ZipLimits::default()
    };
    let err = read_zip_entries(&bomb_zip, &ratio_limits).expect_err("must reject ratio bomb");
    assert!(matches!(err, InterchangeError::ZipBomb(_)));
}

#[test]
fn xml_security_and_two_phase_id_idref_validation() {
    let xxe = r#"<?xml version="1.0"?>
<!DOCTYPE foo [ <!ENTITY lol "lol"> ]>
<Project version="1.0"/>"#;
    assert!(matches!(
        parse_xml(xxe),
        Err(InterchangeError::XmlSecurity(_))
    ));

    // Duplicate ID rejected
    let dup_xml = r#"<Project version="1.0">
  <Application name="A" version="1"/>
  <Structure>
    <Track id="dup" name="T1"/>
    <Track id="dup" name="T2"/>
  </Structure>
</Project>"#;
    let dup_zip =
        write_zip_entries([("project.xml", dup_xml.as_bytes())], ZipMethod::Stored).unwrap();
    assert!(matches!(
        import_dawproject_bytes(&dup_zip),
        Err(InterchangeError::DuplicateId(_))
    ));

    // Unresolved Clip.reference IDREF rejected
    let bad_ref_xml = r#"<Project version="1.0">
  <Application name="A" version="1"/>
  <Structure><Track id="t1" name="T1"/></Structure>
  <Arrangement>
    <Lanes track="t1">
      <Clips><Clip id="c1" time="0" duration="4" reference="missing_clip"/></Clips>
    </Lanes>
  </Arrangement>
</Project>"#;
    let bad_ref_zip =
        write_zip_entries([("project.xml", bad_ref_xml.as_bytes())], ZipMethod::Stored).unwrap();
    assert!(matches!(
        import_dawproject_bytes(&bad_ref_zip),
        Err(InterchangeError::UnresolvedIdRef(_))
    ));
}

#[test]
fn dawproject_references_preserve_source_audio_and_warps_in_both_directions() {
    let xml = br#"<Project version="1.0"><Structure><Track id="t" name="T"/></Structure>
      <Arrangement><Lanes track="t"><Clips>
        <Clip id="a" time="0" reference="b"/>
        <Clip id="b" time="4" reference="root"/>
        <Clip id="root" time="8"><Warps contentTimeUnit="beats">
          <Audio gain="-3.25" duration="1"><File path="audio/t.wav"/></Audio>
          <Warp time="0" contentTime="0"/><Warp time="2" contentTime="1"/>
        </Warps></Clip>
        <Clip id="c" time="12" reference="a"/>
      </Clips></Lanes></Arrangement></Project>"#;
    let archive = write_zip_entries(
        [
            ("project.xml", xml.as_slice()),
            ("audio/t.wav", b"wav data"),
        ],
        ZipMethod::Stored,
    )
    .unwrap();
    let (project, _) = import_dawproject_bytes(&archive).unwrap();
    let clips = &project.tracks[0].clips;
    assert_eq!(clips.len(), 4);
    assert_eq!(project.assets.len(), 1);
    assert!(matches!(clips[2].content, ClipContent::Audio(_)));
    assert_eq!(clips[2].warp_markers.len(), 2);
    assert!(clips[2].link_id.is_some());
    for (index, clip) in clips.iter().enumerate() {
        assert_eq!(clip.start, Tick(index as i64 * PPQ * 4));
        assert_eq!(clip.content, clips[2].content);
        assert_eq!(clip.warp_markers, clips[2].warp_markers);
        assert_eq!(clip.link_id, clips[2].link_id);
    }
}

#[test]
fn dawproject_references_reject_cycles_and_non_clip_targets() {
    for target in ["alias", "t"] {
        let xml = format!(
            r#"<Project version="1.0"><Structure><Track id="t" name="T"/></Structure>
          <Arrangement><Lanes track="t"><Clips>
            <Clip id="alias" reference="other"/><Clip id="other" reference="{target}"/>
          </Clips></Lanes></Arrangement></Project>"#
        );
        let archive =
            write_zip_entries([("project.xml", xml.as_bytes())], ZipMethod::Stored).unwrap();
        assert!(
            matches!(
                import_dawproject_bytes(&archive),
                Err(InterchangeError::UnresolvedIdRef(_))
            ),
            "{target}"
        );
    }
}

#[test]
fn dawproject_atomic_export_preserves_existing_target_on_failure_and_handles_warps_devices() {
    let dir = unique_temp_dir("atomic");
    let target = dir.join("song.dawproject");
    fs::write(&target, b"ORIGINAL_PROTECTED_BYTES").expect("seed target");

    // Attempt export with invalid duplicate/empty? Actually trigger write failure by pointing to a non-existent directory
    let missing_dir_target = dir.join("does_not_exist").join("song.dawproject");
    let proj = InterchangeProject {
        tracks: vec![TrackIr {
            id: "t1".to_owned(),
            name: "AudioTrack".to_owned(),
            kind: TrackKind::Audio,
            parent_id: None,
            color: None,
            channel: ChannelIr {
                id: "ch1".to_owned(),
                ..ChannelIr::default()
            },
            devices: vec![],
            clips: vec![ClipIr {
                id: "ac1".to_owned(),
                name: Some("Loop".to_owned()),
                track_id: "t1".to_owned(),
                link_id: None,
                reference_clip_id: None,
                muted: false,
                start: Tick(0),
                length: Tick(960 * 4),
                loop_start: None,
                loop_end: None,
                content: ClipContent::Audio(AudioClipIr {
                    asset_id: "a1".to_owned(),
                    sample_rate: Some(48_000),
                    channels: Some(2),
                    source_offset_seconds: 0.0,
                    duration_seconds: 2.0,
                    gain_db: 0.0,
                    time_unit: TimeUnit::Seconds,
                }),
                warp_markers: vec![
                    WarpMarkerIr {
                        source_time: 0.0,
                        beat_time: 0.0,
                        time_unit: TimeUnit::Seconds,
                    },
                    WarpMarkerIr {
                        source_time: 1.0,
                        beat_time: 2.0,
                        time_unit: TimeUnit::Seconds,
                    },
                ],
            }],
            automation_lanes: vec![],
        }],
        assets: vec![
            AssetIr::new(
                "a1",
                "audio/loop.wav",
                "loop.wav",
                None,
                b"RIFF_LOOP_A".to_vec(),
            ),
            AssetIr::new(
                "a2",
                "audio/dup.wav",
                "dup.wav",
                None,
                b"RIFF_LOOP_A".to_vec(),
            ),
        ],
        ..InterchangeProject::default()
    };

    assert!(export_dawproject_file(&missing_dir_target, &proj).is_err());
    // Original file untouched
    assert_eq!(fs::read(&target).unwrap(), b"ORIGINAL_PROTECTED_BYTES");

    // Now export to `target` atomically and verify roundtrip + asset BLAKE3 dedup
    export_dawproject_file(&target, &proj).expect("atomic export succeeds");
    assert!(!dir.join("song.dawproject.dawproject.tmp").exists());
    let (reloaded, _) = import_dawproject_file(&target).expect("reimport atomic file");
    assert_eq!(reloaded.assets.len(), 1);
    assert_eq!(reloaded.tracks[0].clips[0].warp_markers.len(), 2);
    assert_eq!(
        reloaded.tracks[0].clips[0].warp_markers[1].time_unit,
        TimeUnit::Seconds
    );

    // Also test AllowListPluginResolver suppresses MissingPlugin warning when available
    let xml = r#"<Project version="1.0">
  <Application name="App" version="1"/>
  <Structure>
    <Track id="t1" name="T1">
      <Channel id="c1">
        <Devices>
          <Vst3Plugin id="v1" pluginID="FUID-123" deviceName="MyVST3"/>
          <Equalizer id="eq1" deviceName="PEQ"/>
          <Compressor id="cmp1" deviceName="Comp"/>
        </Devices>
      </Channel>
    </Track>
  </Structure>
</Project>"#;
    let z = write_zip_entries([("project.xml", xml.as_bytes())], ZipMethod::Stored).unwrap();
    let resolver = AllowListPluginResolver::with_ids(["FUID-123".to_owned()]);
    let (ir, rep) = import_dawproject_bytes_with_resolver(&z, &resolver).unwrap();
    assert!(!rep.has_warnings());
    assert!(rep.has_approximations()); // Compressor mapped with Approximated
    assert_eq!(ir.tracks[0].devices.len(), 3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ump_framing_midi2_precision_downgrade_loss_and_midici_device_profile() {
    assert_eq!(ump_word_count(0x0), 1);
    assert_eq!(ump_word_count(0x2), 1);
    assert_eq!(ump_word_count(0x3), 2);
    assert_eq!(ump_word_count(0x4), 2);
    assert_eq!(ump_word_count(0x5), 4);
    assert_eq!(ump_word_count(0xB), 3);
    assert_eq!(ump_word_count(0xF), 4);

    // Truncated packet rejected
    assert!(matches!(
        import_ump_words(&[0x4090_3C00]),
        Err(InterchangeError::UmpTruncated(_))
    ));
    assert!(matches!(
        import_ump_bytes(&[0x40, 0x90, 0x3C]),
        Err(InterchangeError::UmpTruncated(_))
    ));

    // MIDI 2.0 zero-velocity Note On is NOT Note Off!
    let zero_vel_on = UmpEvent::new(
        Tick(0),
        vec![
            (0x4u32 << 28) | (1u32 << 24) | (0x9u32 << 20) | (5u32 << 16) | (62u32 << 8),
            0x0000_0000,
        ],
    );
    let reg_ctrl = UmpEvent::new(
        Tick(100),
        vec![
            (0x4u32 << 28) | (1u32 << 24) | (5u32 << 16) | (62u32 << 8) | 0x07,
            0x8000_0000,
        ],
    );
    let assign_ctrl = UmpEvent::new(
        Tick(150),
        vec![
            (0x4u32 << 28) | (1u32 << 24) | (0x1u32 << 20) | (5u32 << 16) | (62u32 << 8) | 0x03,
            0x4000_0000,
        ],
    );
    let off_ev = UmpEvent::new(
        Tick(300),
        vec![
            (0x4u32 << 28) | (1u32 << 24) | (0x8u32 << 20) | (5u32 << 16) | (62u32 << 8),
            0x7FFF_0000,
        ],
    );
    let cc_ev = UmpEvent::new(
        Tick(0),
        vec![
            (0x4u32 << 28) | (1u32 << 24) | (0xBu32 << 20) | (5u32 << 16) | (74u32 << 8),
            0x1234_5678,
        ],
    );
    let (ir_zero, _) =
        import_ump_events(&[zero_vel_on, reg_ctrl, assign_ctrl, off_ev, cc_ev]).unwrap();
    let n = match &ir_zero.tracks[0].clips[0].content {
        ClipContent::Notes { notes, .. } => &notes[0],
        _ => panic!("expected note"),
    };
    assert_eq!(n.velocity_u16, 0);
    assert_eq!(n.length, Tick(300));
    assert_eq!(n.expression_lanes.len(), 2);

    // Downgrade to MIDI 1.0 logs approximations + dropped per-note expr + group>0 collision
    let mut proj_for_down = ir_zero.clone();
    if let ClipContent::Notes { notes, .. } = &mut proj_for_down.tracks[0].clips[0].content {
        notes[0].velocity_u16 = 0x9123;
        notes[0].pitch_7_9 = Some(Pitch7_9::from_semitone_and_cents(62, 25.0));
    }
    let (m1_events, down_report) = export_ump_midi1(&proj_for_down).unwrap();
    assert!(!m1_events.is_empty());
    assert!(down_report.has_approximations());
    assert!(down_report.has_drops());
    assert!(!down_report
        .items_in_domain(LossDomain::Expression)
        .is_empty());
    assert!(!down_report.items_in_domain(LossDomain::Routing).is_empty());

    // MIDI 2.0 export preserves everything losslessly
    let (m2_events, m2_report) = export_ump_midi2(&proj_for_down).unwrap();
    assert!(m2_report.is_lossless());
    assert!(m2_events.len() >= 4);

    // Multi-packet SysEx7 MIDI-CI Property Exchange -> non-RT DeviceProfile
    let json = r#"{"resource":"DeviceInfo","productName":"LotusSynth","manufacturer":"Purloom","version":"2.0","parameters":[{"name":"Cutoff","path":"/cutoff","default":0.5,"min":0.0,"max":1.0}],"presets":[{"name":"Warm Pad","bank":1,"program":4}]}"#;
    let mut ci_bytes = vec![0x7E, 0x7F, 0x0D, 0x35];
    ci_bytes.extend_from_slice(json.as_bytes());
    let mut sysex_events = Vec::new();
    let chunks: Vec<&[u8]> = ci_bytes.chunks(6).collect();
    for (i, ch) in chunks.iter().enumerate() {
        let status = if chunks.len() == 1 {
            0x0u32
        } else if i == 0 {
            0x1u32
        } else if i + 1 == chunks.len() {
            0x3u32
        } else {
            0x2u32
        };
        let mut padded = [0u8; 6];
        padded[..ch.len()].copy_from_slice(ch);
        let w0 = (0x3u32 << 28)
            | (4u32 << 24)
            | (status << 20)
            | ((ch.len() as u32) << 16)
            | (u32::from(padded[0]) << 8)
            | u32::from(padded[1]);
        let w1 = (u32::from(padded[2]) << 24)
            | (u32::from(padded[3]) << 16)
            | (u32::from(padded[4]) << 8)
            | u32::from(padded[5]);
        sysex_events.push(UmpEvent::new(Tick(0), vec![w0, w1]));
    }
    let (ci_ir, _) = import_ump_events(&sysex_events).unwrap();
    assert_eq!(ci_ir.device_profiles.len(), 1);
    assert_eq!(ci_ir.device_profiles[0].name.as_deref(), Some("LotusSynth"));
    assert_eq!(ci_ir.device_profiles[0].parameters.len(), 1);
    assert_eq!(ci_ir.device_profiles[0].presets.len(), 1);
}

#[test]
fn smf_vlq_running_status_u128_ppq_type0_type2_latin1_and_roundtrip() {
    // > 4-byte VLQ rejected
    let bad_vlq = build_smf(
        1,
        480,
        &[vec![0x81, 0x80, 0x80, 0x80, 0x00, 0xFF, 0x2F, 0x00]],
    );
    assert!(matches!(
        import_smf(&bad_vlq, &SmfImportOptions::default()),
        Err(InterchangeError::MalformedVlq(_))
    ));

    // Running status cleared on SysEx / Meta -> orphaned data byte fails
    let mut bad_rs_trk = Vec::new();
    push_vlq(0, &mut bad_rs_trk);
    bad_rs_trk.extend_from_slice(&[0x90, 60, 100]);
    push_vlq(0, &mut bad_rs_trk);
    bad_rs_trk.extend_from_slice(&[0xFF, 0x01, 0x01, b'A']); // clears running status
    push_vlq(10, &mut bad_rs_trk);
    bad_rs_trk.extend_from_slice(&[62, 100]); // missing status!
    let bad_rs = build_smf(1, 480, &[bad_rs_trk]);
    assert!(matches!(
        import_smf(&bad_rs, &SmfImportOptions::default()),
        Err(InterchangeError::MissingRunningStatus(_))
    ));

    // Type 0 demux + Latin-1 fallback + non-exact PPQ (384 -> 960) + SysEx sidecar + u64 cumulative ticks
    let mut t0 = Vec::new();
    // Meta text with invalid UTF-8 (Latin-1 0xE9 = 'é')
    push_vlq(0, &mut t0);
    t0.extend_from_slice(&[0xFF, 0x01, 0x04, b'C', b'a', b'f', 0xE9]);
    // SysEx
    push_vlq(0, &mut t0);
    t0.extend_from_slice(&[0xF0, 0x03, 0x7E, 0x01, 0xF7]);
    // Channel 0 Note at tick 1 -> 1 * 960 / 384 = 2.5 (non-exact!)
    push_vlq(1, &mut t0);
    t0.extend_from_slice(&[0x90, 60, 100]);
    push_vlq(384, &mut t0);
    t0.extend_from_slice(&[0x80, 60, 55]);
    // Channel 1 Note using running status
    push_vlq(0, &mut t0);
    t0.extend_from_slice(&[0x91, 64, 90]);
    push_vlq(384, &mut t0);
    t0.extend_from_slice(&[64, 0]); // running status 0x91, vel 0 -> NoteOff
    push_vlq(0, &mut t0);
    t0.extend_from_slice(&[0xFF, 0x2F, 0x00]);

    let smf0 = build_smf(0, 384, &[t0]);
    let (ir0, rep0) = import_smf(&smf0, &SmfImportOptions::default()).unwrap();
    assert_eq!(ir0.metadata.comment.as_deref(), Some("Café"));
    assert_eq!(ir0.raw_midi_sidecar.len(), 1);
    assert_eq!(ir0.raw_midi_sidecar[0].kind, RawMidiKind::SysEx7);
    assert_eq!(ir0.tracks.len(), 2);
    assert!(rep0.has_approximations()); // non-exact PPQ 384->960

    // Type 2 PreserveScenes vs FlattenSequential
    let mut p1 = Vec::new();
    push_vlq(0, &mut p1);
    p1.extend_from_slice(&[0x90, 60, 100]);
    push_vlq(480, &mut p1);
    p1.extend_from_slice(&[0x80, 60, 0, 0x00, 0xFF, 0x2F, 0x00]);
    let p2 = p1.clone();
    let smf2 = build_smf(2, 480, &[p1, p2]);
    let (ir2_scenes, _) = import_smf(&smf2, &SmfImportOptions::default()).unwrap();
    assert_eq!(ir2_scenes.scenes.len(), 2);
    assert_eq!(ir2_scenes.launcher_slots.len(), 2);

    let flat_opts = SmfImportOptions {
        type2_policy: SmfType2Policy::FlattenSequential,
        ..SmfImportOptions::default()
    };
    let (ir2_flat, rep2_flat) = import_smf(&smf2, &flat_opts).unwrap();
    assert!(rep2_flat.has_approximations());
    assert_eq!(ir2_flat.tracks[0].clips.len(), 2);
    assert_eq!(ir2_flat.tracks[0].clips[1].start, Tick(PPQ));

    // Export SMF and re-import roundtrip
    let (exported_smf, _) = export_smf(&ir2_flat, &SmfExportOptions::default()).unwrap();
    let (reimported_smf, _) = import_smf(&exported_smf, &SmfImportOptions::default()).unwrap();
    assert_eq!(reimported_smf.tracks.len(), 1);

    // Unused helper sanity for clip/lane roundtrip
    let _ = (
        AutomationLaneIr {
            id: "l1".to_owned(),
            target: AutomationTargetIr {
                target_id: None,
                track_id: None,
                device_id: None,
                param_id: None,
                channel: Some(0),
                group: None,
                cc: Some(1),
                rpn: None,
                nrpn: None,
                kind: AutomationTargetKind::ControlChange,
            },
            unit: None,
            points: vec![AutomationPointIr {
                time: Tick::ZERO,
                value: 0.5,
                raw_u32: None,
                shape: AutomationCurveShape::Linear,
            }],
        },
        TempoPoint {
            tick: Tick::ZERO,
            tempo: MilliBpm(120_000),
        },
        TimeSigPoint {
            tick: Tick::ZERO,
            meter: Meter::default(),
        },
        NoteIr::new("n", Tick::ZERO, Tick(480), 60, 0x8000),
        NoteExpressionLane {
            kind: NoteExpressionKind::Timbre,
            points: vec![NoteExpressionPoint {
                offset: Tick::ZERO,
                value_u32: 0,
                normalized: 0.0,
            }],
        },
        ClipLinkId(1),
        PluginParamBinding {
            id: "p".to_owned(),
            name: "P".to_owned(),
            value: None,
            min: None,
            max: None,
            unit: None,
        },
        MissingPluginPlaceholder::new(
            "mp",
            PluginFormat::Vst3,
            "id",
            "name",
            None,
            None,
            false,
            vec![],
            None,
            vec![],
        ),
    );
}

fn write_malicious_raw_zip(raw_name: &str, data: &[u8], unix_mode: u32) -> Vec<u8> {
    let crc = crc32fast::hash(data);
    let name_bytes = raw_name.as_bytes();
    let mut out = Vec::new();
    // LFH
    out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(data);

    let cd_offset = out.len() as u32;
    out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
    out.extend_from_slice(&0x031Eu16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(unix_mode << 16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = (out.len() as u32) - cd_offset;

    // EOCD
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn smf_alternate_policies_ump_sysex8_mt2_scaling_and_xml_depth_limit() {
    // XML nesting depth > 64 rejected
    let mut deep_xml = String::new();
    for i in 0..70 {
        deep_xml.push_str(&format!("<N{i}>"));
    }
    for i in (0..70).rev() {
        deep_xml.push_str(&format!("</N{i}>"));
    }
    assert!(matches!(
        parse_xml(&deep_xml),
        Err(InterchangeError::XmlSecurity(_))
    ));

    // mt = 0x2 MIDI 1.0 CV in UMP: exact min-center-max bit scaling & NoteOn(vel=0) -> NoteOff
    let m1_on_center = UmpEvent::new(
        Tick(0),
        vec![(0x2u32 << 28) | (0x9u32 << 20) | (60u32 << 8) | 0x40],
    );
    let m1_off_v0 = UmpEvent::new(
        Tick(240),
        vec![(0x2u32 << 28) | (0x9u32 << 20) | (60u32 << 8)],
    );
    let m1_on_max = UmpEvent::new(
        Tick(240),
        vec![(0x2u32 << 28) | (0x9u32 << 20) | (62u32 << 8) | 0x7F],
    );
    let m1_off_max = UmpEvent::new(
        Tick(480),
        vec![(0x2u32 << 28) | (0x8u32 << 20) | (62u32 << 8) | 0x7F],
    );
    let (m1_ir, m1_rep) =
        import_ump_events(&[m1_on_center, m1_off_v0, m1_on_max, m1_off_max]).unwrap();
    assert!(m1_rep.is_lossless());
    let m1_notes = match &m1_ir.tracks[0].clips[0].content {
        ClipContent::Notes { notes, .. } => notes,
        _ => panic!("expected notes"),
    };
    assert_eq!(m1_notes.len(), 2);
    assert_eq!(m1_notes[0].velocity_u16, 0x8000);
    assert_eq!(m1_notes[1].velocity_u16, 0xFFFF);
    assert_eq!(m1_notes[1].release_velocity_u16, 0xFFFF);

    // mt = 0x5 SysEx8 multi-packet MIDI-CI -> DeviceProfile
    let json =
        r#"{"resource":"ProgramList","productName":"SysEx8Synth","presets":[{"name":"Init"}]}"#;
    let mut ci8 = vec![0x7E, 0x7F, 0x0D, 0x35];
    ci8.extend_from_slice(json.as_bytes());
    let chunks8: Vec<&[u8]> = ci8.chunks(13).collect();
    let mut evs8 = Vec::new();
    for (i, ch) in chunks8.iter().enumerate() {
        let status = if chunks8.len() == 1 {
            0x0u32
        } else if i == 0 {
            0x1u32
        } else if i + 1 == chunks8.len() {
            0x3u32
        } else {
            0x2u32
        };
        let mut p = [0u8; 13];
        p[..ch.len()].copy_from_slice(ch);
        let num_bytes = (ch.len() + 1) as u32;
        let stream_id = 1u32;
        let w0 = (0x5u32 << 28)
            | (status << 20)
            | (num_bytes << 16)
            | (stream_id << 8)
            | u32::from(p[0]);
        let w1 = u32::from_be_bytes([p[1], p[2], p[3], p[4]]);
        let w2 = u32::from_be_bytes([p[5], p[6], p[7], p[8]]);
        let w3 = u32::from_be_bytes([p[9], p[10], p[11], p[12]]);
        evs8.push(UmpEvent::new(Tick::ZERO, vec![w0, w1, w2, w3]));
    }
    let (ir8, _) = import_ump_events(&evs8).unwrap();
    assert_eq!(ir8.device_profiles.len(), 1);
    assert_eq!(ir8.device_profiles[0].name.as_deref(), Some("SysEx8Synth"));

    // SMF alternate policies: FifoStack + PreserveZero + DanglingNotePolicy::Drop + orphan NoteOff + ProjectTempoMap
    let mut trk = Vec::new();
    // Orphan NoteOff
    push_vlq(0, &mut trk);
    trk.extend_from_slice(&[0x80, 50, 20]);
    // Overlapping FIFO stack on key 60: on@0, on@100, off@200, off@300
    push_vlq(0, &mut trk);
    trk.extend_from_slice(&[0x90, 60, 100]);
    push_vlq(100, &mut trk);
    trk.extend_from_slice(&[0x90, 60, 80]);
    push_vlq(100, &mut trk);
    trk.extend_from_slice(&[0x80, 60, 10]);
    push_vlq(100, &mut trk);
    trk.extend_from_slice(&[0x80, 60, 20]);
    // Zero-length note on key 64 @ 300
    push_vlq(0, &mut trk);
    trk.extend_from_slice(&[0x90, 64, 90]);
    push_vlq(0, &mut trk);
    trk.extend_from_slice(&[0x80, 64, 0]);
    // Dangling note on key 67 @ 300 (dropped by policy)
    push_vlq(0, &mut trk);
    trk.extend_from_slice(&[0x90, 67, 70]);
    push_vlq(100, &mut trk);
    trk.extend_from_slice(&[0xFF, 0x2F, 0x00]);

    let smpte_div = i16::from_be_bytes([-24i8 as u8, 40]); // 960 ticks/sec
    let smf_bytes = build_smf(1, smpte_div, &[trk]);
    let opts = SmfImportOptions {
        timebase_policy: TimebasePolicy::ProjectTempoMap(vec![TempoPoint {
            tick: Tick::ZERO,
            tempo: MilliBpm(120_000),
        }]),
        overlap_policy: OverlapPolicy::FifoStack,
        zero_length_policy: ZeroLengthPolicy::PreserveZero,
        dangling_note_policy: DanglingNotePolicy::Drop,
        ..SmfImportOptions::default()
    };
    let (ir_alt, rep_alt) = import_smf(&smf_bytes, &opts).unwrap();
    assert!(rep_alt.has_warnings());
    assert!(rep_alt.has_drops());
    let alt_notes = match &ir_alt.tracks[0].clips[0].content {
        ClipContent::Notes { notes, .. } => notes,
        _ => panic!("expected notes"),
    };
    assert_eq!(alt_notes.len(), 3);
    assert!(alt_notes
        .iter()
        .any(|n| n.key == 64 && n.length == Tick::ZERO));
    assert!(!alt_notes.iter().any(|n| n.key == 67));
}

mod dawproject_staging {
    use super::{
        export_dawproject_file, fs, import_dawproject_file, unique_temp_dir, InterchangeProject,
        PathBuf,
    };
    use std::{collections::BTreeSet, path::Path};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn check(label: &str, blocked: bool, seed: impl FnOnce(&Path, &Path)) {
        let dir = Scratch(unique_temp_dir(label));
        let dest = dir.0.join("song.dawproject");
        let neighbor = dir.0.join("song.dawproject.dawproject.tmp");
        let original = dir.0.join("original.wav");
        fs::write(&original, b"keep this audio").unwrap();
        seed(&original, &neighbor);
        let symlink = neighbor.is_symlink();
        if blocked {
            fs::create_dir(&dest).unwrap();
            fs::write(dest.join("keep"), b"occupied").unwrap();
        } else {
            fs::write(&dest, b"previous export").unwrap();
        }
        let names = || {
            fs::read_dir(&dir.0)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<BTreeSet<_>>()
        };
        let before = names();
        let mut song = InterchangeProject::default();
        song.metadata.title = Some("New take".into());
        let result = export_dawproject_file(&dest, &song);
        assert!(fs::read(&original).unwrap() == b"keep this audio");
        assert_eq!(names(), before);
        assert_eq!(neighbor.is_symlink(), symlink);
        assert!(fs::read(&neighbor).unwrap() == b"keep this audio");
        if blocked {
            result.expect_err("a directory is not an export file");
            assert_eq!(fs::read(dest.join("keep")).unwrap(), b"occupied");
        } else {
            result.unwrap();
            assert!(!dest.is_symlink());
            let (reopened, _) = import_dawproject_file(&dest).unwrap();
            assert_eq!(reopened.metadata.title, song.metadata.title);
        }
    }

    #[test]
    fn overwrite_preserves_an_existing_temporary_file() {
        check("plain", false, |_, path| {
            fs::write(path, b"keep this audio").unwrap()
        });
    }

    #[test]
    fn overwrite_preserves_an_existing_hard_link() {
        check("hard", false, |src, path| fs::hard_link(src, path).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_preserves_an_existing_symbolic_link() {
        check("symbolic", false, |src, path| {
            std::os::unix::fs::symlink(src.file_name().unwrap(), path).unwrap();
        });
    }

    #[cfg(unix)]
    #[test]
    fn archive_replacement_rejects_a_symlink_destination() {
        let dir = Scratch(unique_temp_dir("destination-alias"));
        let original = dir.0.join("song.wav");
        let link = dir.0.join("song.dawproject");
        fs::write(&original, b"existing audio").unwrap();
        std::os::unix::fs::symlink(&original, &link).unwrap();
        export_dawproject_file(&link, &InterchangeProject::default()).unwrap_err();
        assert_eq!(fs::read_link(link).unwrap(), original);
        assert_eq!(fs::read(original).unwrap(), b"existing audio");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn failed_publish_cleans_only_its_own_staging_file() {
        check("blocked", true, |src, path| {
            fs::hard_link(src, path).unwrap()
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn refused_rename_after_writing_the_archive_leaves_no_staging_file() {
        let dir = Scratch(unique_temp_dir("rename-refusal"));
        let dest = dir.0.join("missing.dawproject/");
        assert_eq!(
            fs::symlink_metadata(&dest).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        let marker = dir.0.join("existing.wav");
        fs::write(&marker, b"untouched").unwrap();
        let rename_error = fs::rename(&marker, &dest).unwrap_err();
        let result = export_dawproject_file(&dest, &InterchangeProject::default());
        let super::InterchangeError::AtomicExportFailed(message) = result.unwrap_err() else {
            panic!("expected the filesystem to refuse the final rename");
        };
        assert_eq!(message, rename_error.to_string());
        assert_eq!(fs::read(marker).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}

#[test]
fn dawproject_clip_enable_roundtrips_per_instance_without_changing_linked_audio() {
    let xml = br#"<Project version="1.0">
      <Structure>
        <Track id="t" name="Audio" contentType="audio"><Channel id="ch"><Devices>
          <Utility id="u"><Parameters><RealParameter id="timeline_2" value="0.5"/></Parameters></Utility>
        </Devices></Channel></Track>
        <Track id="timeline_3" name="Unrelated notes" contentType="notes"/>
      </Structure>
      <Arrangement><Lanes track="t"><Clips>
        <Clip id="source_muted" time="0" duration="1" enable="false">
          <Audio timeUnit="seconds" duration="0.5" gain="-3.25"><File path="audio/t.wav"/></Audio>
        </Clip>
        <Clip id="alias_default" time="1" duration="1" reference="source_muted"/>
        <Clip id="source_default" time="2" duration="1">
          <Audio timeUnit="seconds" duration="0.5"><File path="audio/t.wav"/></Audio>
        </Clip>
        <Clip id="alias_muted" time="3" duration="1" enable="0" reference="source_default"/>
        <Clip id="alias_enabled" time="4" duration="1" enable="true" reference="source_muted"/>
      </Clips></Lanes>
      <Lanes track="timeline_3"><Clips>
        <Clip id="unrelated" time="0" duration="1"><Notes><Note id="timeline_1" key="60" time="0" duration="1"/></Notes></Clip>
      </Clips></Lanes></Arrangement>
      <Scenes><Scene id="timeline_4" name="Scene">
        <ClipSlot track="t"><Clip id="launcher_muted" time="0" duration="1" enable="false" reference="source_default"/></ClipSlot>
      </Scene></Scenes>
    </Project>"#;
    let archive = write_zip_entries(
        [
            ("project.xml", xml.as_slice()),
            ("audio/t.wav", b"wav data"),
        ],
        ZipMethod::Stored,
    )
    .unwrap();
    let (project, read_loss) = import_dawproject_bytes(&archive).unwrap();
    assert!(read_loss.is_lossless(), "{read_loss:?}");
    let src = &project.tracks[0].clips;
    assert_eq!(src[0].content, src[1].content);
    assert_eq!(src[0].link_id, src[1].link_id);
    assert_eq!(src[0].link_id, src[4].link_id);
    assert_eq!(src[2].link_id, src[3].link_id);
    assert_eq!(src[2].link_id, project.launcher_slots[0].clip.link_id);
    assert_eq!(project.assets.len(), 1);

    let (exported, write_loss) = export_dawproject_bytes(&project).unwrap();
    assert!(write_loss.is_lossless(), "{write_loss:?}");
    let files = read_zip_entries(&exported, &ZipLimits::default()).unwrap();
    let root = parse_xml(std::str::from_utf8(&files["project.xml"]).unwrap()).unwrap();
    let clips = root
        .child("Arrangement")
        .unwrap()
        .child("Lanes")
        .unwrap()
        .child("Clips")
        .unwrap();
    let by_id = |id: &str| {
        clips
            .children_named("Clip")
            .find(|clip| clip.attr("id") == Some(id))
            .unwrap()
    };
    assert_eq!(by_id("source_muted").attr("enable"), Some("false"));
    assert_eq!(
        by_id("source_muted")
            .child("Audio")
            .unwrap()
            .attr("gain")
            .unwrap()
            .parse::<f64>()
            .unwrap(),
        -3.25
    );
    for id in ["alias_default", "alias_enabled", "source_default"] {
        assert!(
            !matches!(by_id(id).attr("enable"), Some("false" | "0")),
            "{id} inherited mute"
        );
    }
    let muted_timeline = by_id("source_muted")
        .child("Audio")
        .unwrap()
        .attr("id")
        .expect("shared audio must have a timeline ID");
    let audible_timeline = by_id("source_default")
        .child("Audio")
        .unwrap()
        .attr("id")
        .expect("second pool needs its own audio timeline ID");
    assert_ne!(muted_timeline, audible_timeline);
    for collision in ["timeline_1", "timeline_2", "timeline_3", "timeline_4"] {
        assert_ne!(collision, muted_timeline);
        assert_ne!(collision, audible_timeline);
    }
    assert_eq!(
        by_id("alias_default").attr("reference"),
        Some(muted_timeline)
    );
    assert_eq!(
        by_id("alias_muted").attr("reference"),
        Some(audible_timeline)
    );
    assert_eq!(by_id("alias_muted").attr("enable"), Some("false"));
    let launch = root
        .child("Scenes")
        .unwrap()
        .child("Scene")
        .unwrap()
        .child("ClipSlot")
        .unwrap()
        .child("Clip")
        .unwrap();
    assert_eq!(launch.attr("reference"), Some(audible_timeline));
    assert_eq!(launch.attr("enable"), Some("false"));
    let (reopened, _) = import_dawproject_bytes(&exported).unwrap();
    assert_eq!(reopened.tracks[1].id, "timeline_3");
    assert_eq!(reopened.scenes[0].id, "timeline_4");
    let ClipContent::Notes { notes, .. } = &reopened.tracks[1].clips[0].content else {
        panic!("expected unrelated notes");
    };
    assert_eq!(notes[0].id, "timeline_1");
    let DeviceIr::Builtin(utility) = &reopened.tracks[0].devices[0] else {
        panic!("expected unrelated utility");
    };
    assert_eq!(utility.params[0].id, "timeline_2");
}

#[test]
fn dawproject_audio_timeline_reference_import_keeps_instance_enable() {
    let xml = br#"<Project version="1.0">
      <Structure>
        <Track id="other" name="Unrelated"/>
        <Track id="takes" name="Takes" contentType="audio"/>
      </Structure>
      <Arrangement><Lanes timeUnit="beats"><Lanes track="takes"><Clips>
        <Clip time="0" duration="1" contentTimeUnit="seconds" enable="false" reference="timeline_audio"/>
        <Clip time="1" duration="1" contentTimeUnit="seconds">
          <Audio id="timeline_audio" timeUnit="seconds" duration="0.5" channels="2" sampleRate="48000">
            <File path="audio/t.wav"/>
          </Audio>
        </Clip>
      </Clips></Lanes></Lanes></Arrangement>
    </Project>"#;
    let archive = write_zip_entries(
        [
            ("project.xml", xml.as_slice()),
            ("audio/t.wav", b"source media"),
        ],
        ZipMethod::Stored,
    )
    .unwrap();
    let (project, loss) = import_dawproject_bytes(&archive).unwrap();
    assert!(loss.is_lossless(), "{loss:?}");
    assert!(project.tracks[0].clips.is_empty());
    let [alias, source] = project.tracks[1].clips.as_slice() else {
        panic!("the standard arrangement lanes must contain its two audio instances");
    };
    assert!(alias.muted);
    assert!(!source.muted);
    assert_eq!(alias.start, Tick::ZERO);
    assert_eq!(source.start, Tick(PPQ));
    assert_eq!(alias.reference_clip_id.as_deref(), Some(source.id.as_str()));
    assert_eq!(alias.link_id, source.link_id);
    assert!(alias.link_id.is_some());
    assert_eq!(alias.content, source.content);
    let ClipContent::Audio(audio) = &alias.content else {
        panic!("the linked instance must have playable audio content");
    };
    assert_eq!(audio.time_unit, TimeUnit::Seconds);
    assert_eq!(audio.sample_rate, Some(48_000));
    assert_eq!(audio.asset_id, project.assets[0].id);
    assert_eq!(project.assets[0].bytes, b"source media");
}

#[test]
fn dawproject_audio_warps_timeline_reference_preserves_points_and_enabled_alias() {
    let xml = br#"<Project version="1.0">
      <Structure><Track id="t" name="Takes" contentType="audio"/></Structure>
      <Arrangement><Lanes track="t"><Clips>
        <Clip id="warped_source" time="0" duration="2" enable="false">
          <Warps id="warp_timeline" contentTimeUnit="seconds" timeUnit="beats">
            <Audio id="raw_media" timeUnit="seconds" duration="0.5" channels="2" sampleRate="48000">
              <File path="audio/t.wav"/>
            </Audio>
            <Warp time="0" contentTime="0"/>
            <Warp time="2" contentTime="0.5"/>
          </Warps>
        </Clip>
        <Clip id="enabled_alias" time="2" duration="2" enable="true" reference="warp_timeline"/>
        <Clip id="legacy_alias" time="4" duration="2" enable="false" reference="enabled_alias"/>
      </Clips></Lanes></Arrangement>
    </Project>"#;
    let archive = write_zip_entries(
        [
            ("project.xml", xml.as_slice()),
            ("audio/t.wav", b"source media"),
        ],
        ZipMethod::Stored,
    )
    .unwrap();
    let (project, loss) = import_dawproject_bytes(&archive).unwrap();
    assert!(loss.is_lossless(), "{loss:?}");
    let [source, enabled, legacy] = project.tracks[0].clips.as_slice() else {
        panic!("expected one warped source and two linked instances");
    };
    assert!(source.muted && !enabled.muted && legacy.muted);
    assert!(source.link_id.is_some());
    assert_eq!(source.link_id, enabled.link_id);
    assert_eq!(source.link_id, legacy.link_id);
    assert_eq!(enabled.reference_clip_id.as_deref(), Some("warped_source"));
    assert_eq!(legacy.reference_clip_id.as_deref(), Some("enabled_alias"));
    assert_eq!(source.content, enabled.content);
    assert_eq!(source.warp_markers, enabled.warp_markers);
    assert_eq!(source.warp_markers, legacy.warp_markers);
    assert_eq!(
        enabled.warp_markers[1],
        WarpMarkerIr {
            beat_time: 2.0,
            source_time: 0.5,
            time_unit: TimeUnit::Seconds,
        }
    );

    let (archive, loss) = export_dawproject_bytes(&project).unwrap();
    assert!(loss.is_lossless(), "{loss:?}");
    let files = read_zip_entries(&archive, &ZipLimits::default()).unwrap();
    let root = parse_xml(std::str::from_utf8(&files["project.xml"]).unwrap()).unwrap();
    let clips = root
        .child("Arrangement")
        .unwrap()
        .child("Lanes")
        .unwrap()
        .child("Clips")
        .unwrap();
    let [source, enabled, legacy] = clips.children.as_slice() else {
        panic!("expected one warped source and two exported references");
    };
    let warps = source.child("Warps").unwrap();
    let target = warps.attr("id").expect("Warps must carry the IDREF target");
    assert_ne!(Some(target), source.attr("id"));
    assert_ne!(Some(target), warps.child("Audio").unwrap().attr("id"));
    assert_eq!(enabled.attr("reference"), Some(target));
    assert!(enabled.children.is_empty());
    assert_eq!(legacy.attr("reference"), Some(target));
    assert!(legacy.children.is_empty());
    let (reopened, _) = import_dawproject_bytes(&archive).unwrap();
    let [source, enabled, legacy] = reopened.tracks[0].clips.as_slice() else {
        panic!("exported warp references must reopen as three clip instances");
    };
    assert!(source.muted && !enabled.muted && legacy.muted);
    assert_eq!(source.link_id, enabled.link_id);
    assert_eq!(source.link_id, legacy.link_id);
    assert_eq!(source.warp_markers, enabled.warp_markers);
    assert_eq!(source.warp_markers, legacy.warp_markers);
}
