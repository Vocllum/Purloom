use std::collections::{BTreeMap, VecDeque};

use crate::error::{InterchangeError, Result};
use crate::ir::{
    AmbientTempoCacheKey, ApplicationInfo, AutomationCurveShape, AutomationLaneIr,
    AutomationPointIr, AutomationTargetIr, AutomationTargetKind, ChannelIr, ClipContent, ClipIr,
    InterchangeProject, KeySigPoint, LauncherSlotIr, MarkerIr, Meter, MilliBpm, NoteIr,
    ProjectMetadata, RawMidiKind, RawMidiSidecar, SceneIr, TempoPoint, Tick, TimeSigPoint,
    TimebasePolicy, TrackIr, TrackKind, TransportIr, PPQ,
};
use crate::loss::{LossDomain, LossReport, LossSeverity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmfType2Policy {
    PreserveScenes,
    FlattenSequential,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlapPolicy {
    ClosePriorAtTrigger,
    FifoStack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZeroLengthPolicy {
    ClampToMinTick,
    PreserveZero,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DanglingNotePolicy {
    CloseAtEndOfTrack,
    Drop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmfImportOptions {
    pub timebase_policy: TimebasePolicy,
    pub type2_policy: SmfType2Policy,
    pub overlap_policy: OverlapPolicy,
    pub zero_length_policy: ZeroLengthPolicy,
    pub dangling_note_policy: DanglingNotePolicy,
    pub ambient_tempo: MilliBpm,
}

impl Default for SmfImportOptions {
    fn default() -> Self {
        Self {
            timebase_policy: TimebasePolicy::RejectSmpte,
            type2_policy: SmfType2Policy::PreserveScenes,
            overlap_policy: OverlapPolicy::ClosePriorAtTrigger,
            zero_length_policy: ZeroLengthPolicy::ClampToMinTick,
            dangling_note_policy: DanglingNotePolicy::CloseAtEndOfTrack,
            ambient_tempo: MilliBpm::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmfExportOptions {
    pub format: u16,
    pub target_ppq: u16,
}

impl Default for SmfExportOptions {
    fn default() -> Self {
        Self {
            format: 1,
            target_ppq: PPQ as u16,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum SmfDivision {
    Ppq(u16),
    Smpte {
        fps_num: u64,
        fps_den: u64,
        subframes: u8,
    },
}

#[derive(Debug, Clone)]
struct PendingSmfNote {
    raw_start_tick: u64,
    start_tick: Tick,
    channel: u8,
    key: u8,
    velocity: u8,
}

#[derive(Debug, Clone)]
struct ParsedTrackData {
    name: Option<String>,
    end_tick: Tick,
    notes: Vec<NoteIr>,
    lanes: Vec<AutomationLaneIr>,
}

pub fn smf_cache_key(bytes: &[u8], options: &SmfImportOptions) -> AmbientTempoCacheKey {
    AmbientTempoCacheKey::compute(bytes, &options.timebase_policy, options.ambient_tempo)
}

pub fn import_smf(
    bytes: &[u8],
    options: &SmfImportOptions,
) -> Result<(InterchangeProject, LossReport)> {
    let mut report = LossReport::new();
    if bytes.len() < 14 {
        return Err(InterchangeError::SmfFormat(
            "SMF data shorter than 14-byte MThd header".to_owned(),
        ));
    }
    if &bytes[0..4] != b"MThd" {
        return Err(InterchangeError::SmfFormat(
            "missing MThd header magic".to_owned(),
        ));
    }
    let header_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if header_len != 6 {
        return Err(InterchangeError::SmfFormat(format!(
            "invalid MThd length {header_len}, expected 6"
        )));
    }
    let format = u16::from_be_bytes([bytes[8], bytes[9]]);
    if format > 2 {
        return Err(InterchangeError::SmfFormat(format!(
            "unsupported SMF format {format}"
        )));
    }
    let ntrks = u16::from_be_bytes([bytes[10], bytes[11]]);
    if ntrks == 0 {
        return Err(InterchangeError::SmfFormat(
            "SMF header declares 0 tracks".to_owned(),
        ));
    }
    if format == 0 && ntrks != 1 {
        return Err(InterchangeError::SmfFormat(format!(
            "SMF Type 0 must have exactly 1 MTrk chunk, found {ntrks}"
        )));
    }
    let raw_div = i16::from_be_bytes([bytes[12], bytes[13]]);
    if raw_div == 0 {
        return Err(InterchangeError::SmfFormat(
            "SMF division must not be 0".to_owned(),
        ));
    }

    let division = if raw_div > 0 {
        SmfDivision::Ppq(raw_div as u16)
    } else {
        let fps_byte = (raw_div >> 8) as i8;
        let subframes = (raw_div & 0x00FF) as u8;
        if subframes == 0 {
            return Err(InterchangeError::SmfFormat(
                "SMPTE subframes per frame must not be 0".to_owned(),
            ));
        }
        let (fps_num, fps_den) = match fps_byte {
            -24 => (24, 1),
            -25 => (25, 1),
            -29 => (30_000, 1001),
            -30 => (30, 1),
            other => {
                return Err(InterchangeError::SmfFormat(format!(
                    "invalid SMPTE frame rate {other}"
                )));
            }
        };
        if matches!(options.timebase_policy, TimebasePolicy::RejectSmpte) {
            return Err(InterchangeError::SmpteRejected(format!(
                "SMPTE timecode ({fps_byte} fps, {subframes} subframes) rejected by TimebasePolicy::RejectSmpte"
            )));
        }
        report.push(
            LossSeverity::Warning,
            LossDomain::Timebase,
            "MThd.division",
            format!("SMF uses SMPTE timebase ({fps_byte} fps x {subframes} subframes); musical ticks depend on TimebasePolicy"),
            format!("projected via {:?}", options.timebase_policy),
        );
        SmfDivision::Smpte {
            fps_num,
            fps_den,
            subframes,
        }
    };

    let mut project = InterchangeProject {
        application: ApplicationInfo {
            name: "SMF Import".to_owned(),
            version: "1.0".to_owned(),
        },
        metadata: ProjectMetadata::default(),
        transport: TransportIr::default(),
        tracks: Vec::new(),
        scenes: Vec::new(),
        launcher_slots: Vec::new(),
        assets: Vec::new(),
        raw_midi_sidecar: Vec::new(),
        device_profiles: Vec::new(),
        ..InterchangeProject::default()
    };

    let mut cursor = 14usize;
    let mut parsed_tracks = Vec::with_capacity(usize::from(ntrks));
    let mut non_exact_ppq_events = 0usize;

    for track_idx in 0..usize::from(ntrks) {
        if cursor + 8 > bytes.len() {
            return Err(InterchangeError::SmfFormat(format!(
                "truncated MTrk chunk header at track {track_idx}"
            )));
        }
        if &bytes[cursor..cursor + 4] != b"MTrk" {
            return Err(InterchangeError::SmfFormat(format!(
                "expected MTrk magic at track {track_idx}"
            )));
        }
        let chunk_len = u32::from_be_bytes([
            bytes[cursor + 4],
            bytes[cursor + 5],
            bytes[cursor + 6],
            bytes[cursor + 7],
        ]) as usize;
        cursor += 8;
        let chunk_end = cursor
            .checked_add(chunk_len)
            .ok_or_else(|| InterchangeError::SmfFormat("MTrk chunk length overflow".to_owned()))?;
        if chunk_end > bytes.len() {
            return Err(InterchangeError::SmfFormat(format!(
                "truncated MTrk chunk body at track {track_idx}: needed {chunk_len} bytes"
            )));
        }
        let chunk = &bytes[cursor..chunk_end];
        cursor = chunk_end;

        let parsed = parse_mtrk(
            track_idx,
            chunk,
            division,
            options,
            &mut project,
            &mut report,
            &mut non_exact_ppq_events,
        )?;
        parsed_tracks.push(parsed);
    }

    if non_exact_ppq_events > 0 {
        if let SmfDivision::Ppq(src_ppq) = division {
            report.push(
                LossSeverity::Approximated,
                LossDomain::Timebase,
                "MThd.division",
                format!(
                    "{non_exact_ppq_events} event tick(s) from source PPQ {src_ppq} were not exact multiples at 960 PPQ"
                ),
                "rounded via u128 rational floor(tick * 960 / src_ppq) independently per endpoint",
            );
        }
    }

    // Sort global transport events deterministically
    project.transport.tempo_points.sort_by_key(|p| p.tick);
    project.transport.time_signatures.sort_by_key(|p| p.tick);
    project.transport.key_signatures.sort_by_key(|p| p.tick);
    project.transport.markers.sort_by_key(|p| p.tick);

    match format {
        0 => {
            // Demultiplex single MTrk into per-channel tracks
            let parsed = parsed_tracks.into_iter().next().unwrap_or(ParsedTrackData {
                name: None,
                end_tick: Tick::ZERO,
                notes: Vec::new(),
                lanes: Vec::new(),
            });
            if let Some(title) = parsed.name.clone() {
                project.metadata.title = Some(title);
            }
            let mut by_chan_notes: BTreeMap<u8, Vec<NoteIr>> = BTreeMap::new();
            for n in parsed.notes {
                by_chan_notes.entry(n.channel).or_default().push(n);
            }
            let mut by_chan_lanes: BTreeMap<u8, Vec<AutomationLaneIr>> = BTreeMap::new();
            for l in parsed.lanes {
                let ch = l.target.channel.unwrap_or(0);
                by_chan_lanes.entry(ch).or_default().push(l);
            }
            let mut all_chans: BTreeMap<u8, ()> = BTreeMap::new();
            for ch in by_chan_notes.keys().chain(by_chan_lanes.keys()) {
                all_chans.insert(*ch, ());
            }
            for ch in all_chans.keys() {
                let notes = by_chan_notes.remove(ch).unwrap_or_default();
                let lanes = by_chan_lanes.remove(ch).unwrap_or_default();
                let clip_len = notes
                    .iter()
                    .map(|n| Tick(n.start.0.saturating_add(n.length.0)))
                    .max()
                    .unwrap_or(parsed.end_tick)
                    .max(Tick(1));
                let trk_id = format!("smf_ch_{}", ch + 1);
                let mut clips = Vec::new();
                if !notes.is_empty() {
                    clips.push(ClipIr {
                        id: format!("smf_clip_ch_{}", ch + 1),
                        name: Some(format!("Channel {}", ch + 1)),
                        track_id: trk_id.clone(),
                        link_id: None,
                        reference_clip_id: None,
                        muted: false,
                        start: Tick::ZERO,
                        length: clip_len,
                        loop_start: None,
                        loop_end: None,
                        content: ClipContent::Notes {
                            notes,
                            automation: Vec::new(),
                        },
                        warp_markers: Vec::new(),
                    });
                }
                project.tracks.push(TrackIr {
                    id: trk_id.clone(),
                    name: format!("Channel {}", ch + 1),
                    kind: TrackKind::Notes,
                    parent_id: None,
                    color: None,
                    channel: ChannelIr {
                        id: format!("ch_{trk_id}"),
                        ..ChannelIr::default()
                    },
                    devices: Vec::new(),
                    clips,
                    automation_lanes: lanes,
                });
            }
        }
        1 => {
            for (idx, parsed) in parsed_tracks.into_iter().enumerate() {
                if idx == 0 && project.metadata.title.is_none() {
                    project.metadata.title = parsed.name.clone();
                }
                if parsed.notes.is_empty() && parsed.lanes.is_empty() && idx == 0 {
                    continue;
                }
                let trk_id = format!("smf_trk_{}", idx + 1);
                let trk_name = parsed.name.unwrap_or_else(|| format!("Track {}", idx + 1));
                let clip_len = parsed
                    .notes
                    .iter()
                    .map(|n| Tick(n.start.0.saturating_add(n.length.0)))
                    .max()
                    .unwrap_or(parsed.end_tick)
                    .max(Tick(1));
                let mut clips = Vec::new();
                if !parsed.notes.is_empty() {
                    clips.push(ClipIr {
                        id: format!("smf_clip_{}", idx + 1),
                        name: Some(trk_name.clone()),
                        track_id: trk_id.clone(),
                        link_id: None,
                        reference_clip_id: None,
                        muted: false,
                        start: Tick::ZERO,
                        length: clip_len,
                        loop_start: None,
                        loop_end: None,
                        content: ClipContent::Notes {
                            notes: parsed.notes,
                            automation: Vec::new(),
                        },
                        warp_markers: Vec::new(),
                    });
                }
                project.tracks.push(TrackIr {
                    id: trk_id.clone(),
                    name: trk_name,
                    kind: TrackKind::Notes,
                    parent_id: None,
                    color: None,
                    channel: ChannelIr {
                        id: format!("ch_{trk_id}"),
                        ..ChannelIr::default()
                    },
                    devices: Vec::new(),
                    clips,
                    automation_lanes: parsed.lanes,
                });
            }
        }
        2 => match options.type2_policy {
            SmfType2Policy::PreserveScenes => {
                let trk_id = "smf_type2_trk".to_owned();
                let mut all_lanes = Vec::new();
                for (idx, parsed) in parsed_tracks.into_iter().enumerate() {
                    let scene_id = format!("smf_scene_{}", idx + 1);
                    let scene_name = parsed
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("Pattern {}", idx + 1));
                    project.scenes.push(SceneIr {
                        id: scene_id.clone(),
                        name: scene_name.clone(),
                        index: idx as u32,
                    });
                    let clip_len = parsed
                        .notes
                        .iter()
                        .map(|n| Tick(n.start.0.saturating_add(n.length.0)))
                        .max()
                        .unwrap_or(parsed.end_tick)
                        .max(Tick(1));
                    let clip = ClipIr {
                        id: format!("smf_pattern_clip_{}", idx + 1),
                        name: Some(scene_name),
                        track_id: trk_id.clone(),
                        link_id: None,
                        reference_clip_id: None,
                        muted: false,
                        start: Tick::ZERO,
                        length: clip_len,
                        loop_start: None,
                        loop_end: None,
                        content: ClipContent::Notes {
                            notes: parsed.notes,
                            automation: parsed.lanes.clone(),
                        },
                        warp_markers: Vec::new(),
                    };
                    project.launcher_slots.push(LauncherSlotIr {
                        id: format!("smf_slot_{}", idx + 1),
                        track_id: trk_id.clone(),
                        scene_id,
                        clip,
                    });
                    all_lanes.extend(parsed.lanes);
                }
                project.tracks.push(TrackIr {
                    id: trk_id.clone(),
                    name: "SMF Type 2 Patterns".to_owned(),
                    kind: TrackKind::Notes,
                    parent_id: None,
                    color: None,
                    channel: ChannelIr {
                        id: format!("ch_{trk_id}"),
                        ..ChannelIr::default()
                    },
                    devices: Vec::new(),
                    clips: Vec::new(),
                    automation_lanes: all_lanes,
                });
            }
            SmfType2Policy::FlattenSequential => {
                let trk_id = "smf_type2_flat".to_owned();
                let mut clips = Vec::new();
                let mut all_lanes = Vec::new();
                let mut seq_offset = Tick::ZERO;
                for (idx, mut parsed) in parsed_tracks.into_iter().enumerate() {
                    let pattern_len = parsed
                        .notes
                        .iter()
                        .map(|n| Tick(n.start.0.saturating_add(n.length.0)))
                        .max()
                        .unwrap_or(parsed.end_tick)
                        .max(Tick(1));
                    for note in &mut parsed.notes {
                        note.start = Tick(note.start.0.saturating_add(seq_offset.0));
                    }
                    for lane in &mut parsed.lanes {
                        for pt in &mut lane.points {
                            pt.time = Tick(pt.time.0.saturating_add(seq_offset.0));
                        }
                    }
                    clips.push(ClipIr {
                        id: format!("smf_seq_clip_{}", idx + 1),
                        name: parsed.name.or_else(|| Some(format!("Pattern {}", idx + 1))),
                        track_id: trk_id.clone(),
                        link_id: None,
                        reference_clip_id: None,
                        muted: false,
                        start: seq_offset,
                        length: pattern_len,
                        loop_start: None,
                        loop_end: None,
                        content: ClipContent::Notes {
                            notes: parsed.notes,
                            automation: Vec::new(),
                        },
                        warp_markers: Vec::new(),
                    });
                    all_lanes.extend(parsed.lanes);
                    seq_offset = Tick(seq_offset.0.saturating_add(pattern_len.0));
                }
                project.tracks.push(TrackIr {
                    id: trk_id.clone(),
                    name: "SMF Type 2 Flattened".to_owned(),
                    kind: TrackKind::Notes,
                    parent_id: None,
                    color: None,
                    channel: ChannelIr {
                        id: format!("ch_{trk_id}"),
                        ..ChannelIr::default()
                    },
                    devices: Vec::new(),
                    clips,
                    automation_lanes: all_lanes,
                });
                report.push(
                    LossSeverity::Approximated,
                    LossDomain::Timebase,
                    "MThd.format=2",
                    "SMF Type 2 sequential patterns flattened onto a single arrangement timeline",
                    "SmfType2Policy::FlattenSequential",
                );
            }
        },
        _ => unreachable!(),
    }

    Ok((project, report))
}

fn parse_mtrk(
    track_idx: usize,
    chunk: &[u8],
    division: SmfDivision,
    options: &SmfImportOptions,
    project: &mut InterchangeProject,
    report: &mut LossReport,
    non_exact_ppq_events: &mut usize,
) -> Result<ParsedTrackData> {
    let mut pos = 0usize;
    let mut acc_tick: u64 = 0;
    let mut running_status: Option<u8> = None;
    let mut track_name: Option<String> = None;
    let mut notes = Vec::new();
    let mut note_seq = 0usize;
    let mut active_notes: BTreeMap<(u8, u8), VecDeque<PendingSmfNote>> = BTreeMap::new();
    let mut lanes: BTreeMap<(u8, u8, Option<u8>), AutomationLaneIr> = BTreeMap::new();
    let mut saw_eot = false;

    while pos < chunk.len() {
        let delta = read_smf_vlq(chunk, &mut pos, track_idx)?;
        acc_tick = acc_tick.checked_add(u64::from(delta)).ok_or_else(|| {
            InterchangeError::TickOverflow(format!("MTrk {track_idx} tick accumulator overflow"))
        })?;
        let (cur_tick, exact) = convert_raw_tick(acc_tick, division, &options.timebase_policy);
        if !exact {
            *non_exact_ppq_events += 1;
        }

        let first = *chunk.get(pos).ok_or_else(|| {
            InterchangeError::SmfFormat(format!("unexpected EOF after delta in MTrk {track_idx}"))
        })?;

        let (status, first_data) = if first >= 0x80 {
            pos += 1;
            if first == 0xFF {
                running_status = None;
                let meta_type = *chunk.get(pos).ok_or_else(|| {
                    InterchangeError::SmfFormat(format!("truncated meta type in MTrk {track_idx}"))
                })?;
                pos += 1;
                let meta_len = read_smf_vlq(chunk, &mut pos, track_idx)? as usize;
                let meta_end = pos.checked_add(meta_len).ok_or_else(|| {
                    InterchangeError::SmfFormat("meta length overflow".to_owned())
                })?;
                let meta_data = chunk.get(pos..meta_end).ok_or_else(|| {
                    InterchangeError::SmfFormat(format!("truncated meta event in MTrk {track_idx}"))
                })?;
                pos = meta_end;

                handle_meta_event(
                    track_idx,
                    cur_tick,
                    meta_type,
                    meta_data,
                    &mut track_name,
                    project,
                    report,
                )?;
                if meta_type == 0x2F {
                    saw_eot = true;
                    break;
                }
                continue;
            } else if first == 0xF0 || first == 0xF7 {
                running_status = None;
                let sysex_len = read_smf_vlq(chunk, &mut pos, track_idx)? as usize;
                let sysex_end = pos.checked_add(sysex_len).ok_or_else(|| {
                    InterchangeError::SmfFormat("SysEx length overflow".to_owned())
                })?;
                let sysex_data = chunk.get(pos..sysex_end).ok_or_else(|| {
                    InterchangeError::SmfFormat(format!(
                        "truncated SysEx event in MTrk {track_idx}"
                    ))
                })?;
                pos = sysex_end;

                let mut full = Vec::with_capacity(sysex_data.len() + 1);
                full.push(first);
                full.extend_from_slice(sysex_data);
                project.raw_midi_sidecar.push(RawMidiSidecar {
                    source_locator: format!("MTrk[{track_idx}]@tick({})", cur_tick.0),
                    tick: cur_tick,
                    channel: None,
                    group: None,
                    kind: RawMidiKind::SysEx7,
                    raw_bytes: full,
                });
                report.push(
                    LossSeverity::Info,
                    LossDomain::Metadata,
                    format!("MTrk[{track_idx}]@tick({})", cur_tick.0),
                    "SMF SysEx message preserved in RawMidiSidecar",
                    "RawMidiSidecar",
                );
                continue;
            } else if first >= 0xF1 {
                return Err(InterchangeError::SmfFormat(format!(
                    "unexpected system status {first:#04x} in MTrk {track_idx}"
                )));
            } else {
                running_status = Some(first);
                let d1 = *chunk.get(pos).ok_or_else(|| {
                    InterchangeError::SmfFormat(format!("truncated MIDI event in MTrk {track_idx}"))
                })?;
                pos += 1;
                (first, d1)
            }
        } else {
            let rs = running_status.ok_or_else(|| {
                InterchangeError::MissingRunningStatus(format!(
                    "MTrk {track_idx} offset {pos} byte {first:#04x}"
                ))
            })?;
            pos += 1;
            (rs, first)
        };

        let status_nibble = status & 0xF0;
        let channel = status & 0x0F;
        let d2 = if matches!(status_nibble, 0xC0 | 0xD0) {
            0
        } else {
            let b = *chunk.get(pos).ok_or_else(|| {
                InterchangeError::SmfFormat(format!("truncated 2nd data byte in MTrk {track_idx}"))
            })?;
            pos += 1;
            b
        };

        match status_nibble {
            0x90 if (d2 & 0x7F) > 0 => {
                let key = first_data & 0x7F;
                let vel = d2 & 0x7F;
                let queue = active_notes.entry((channel, key)).or_default();
                if !queue.is_empty() {
                    match options.overlap_policy {
                        OverlapPolicy::ClosePriorAtTrigger => {
                            if let Some(prior) = queue.pop_front() {
                                let closed = finalize_smf_note(
                                    track_idx,
                                    &mut note_seq,
                                    prior,
                                    cur_tick,
                                    0,
                                    options.zero_length_policy,
                                    report,
                                );
                                notes.push(closed);
                                report.push(
                                    LossSeverity::Approximated,
                                    LossDomain::Note,
                                    format!("MTrk[{track_idx}].ch{channel}.k{key}@{}", cur_tick.0),
                                    "overlapping same-(channel, pitch) NoteOn re-triggered while prior note active",
                                    "closed prior note at re-trigger tick (ClosePriorAtTrigger)",
                                );
                            }
                        }
                        OverlapPolicy::FifoStack => {
                            report.push(
                                LossSeverity::Info,
                                LossDomain::Note,
                                format!("MTrk[{track_idx}].ch{channel}.k{key}@{}", cur_tick.0),
                                "overlapping same-(channel, pitch) NoteOn stacked in FIFO queue",
                                "OverlapPolicy::FifoStack",
                            );
                        }
                    }
                }
                queue.push_back(PendingSmfNote {
                    raw_start_tick: acc_tick,
                    start_tick: cur_tick,
                    channel,
                    key,
                    velocity: vel,
                });
            }
            0x80 | 0x90 => {
                let key = first_data & 0x7F;
                let rel_vel = if status_nibble == 0x80 { d2 & 0x7F } else { 0 };
                let queue = active_notes.entry((channel, key)).or_default();
                if let Some(prior) = queue.pop_front() {
                    let closed = finalize_smf_note(
                        track_idx,
                        &mut note_seq,
                        prior,
                        cur_tick,
                        rel_vel,
                        options.zero_length_policy,
                        report,
                    );
                    notes.push(closed);
                } else {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Note,
                        format!("MTrk[{track_idx}].ch{channel}.k{key}@{}", cur_tick.0),
                        "orphan NoteOff without active NoteOn",
                        "ignored orphan NoteOff",
                    );
                }
            }
            0xB0 => {
                let cc = first_data & 0x7F;
                let val = d2 & 0x7F;
                let lane =
                    lanes
                        .entry((channel, 0xB0, Some(cc)))
                        .or_insert_with(|| AutomationLaneIr {
                            id: format!("smf_t{track_idx}_ch{channel}_cc{cc}"),
                            target: AutomationTargetIr {
                                target_id: None,
                                track_id: None,
                                device_id: None,
                                param_id: None,
                                channel: Some(channel),
                                group: None,
                                cc: Some(cc),
                                rpn: None,
                                nrpn: None,
                                kind: AutomationTargetKind::ControlChange,
                            },
                            unit: None,
                            points: Vec::new(),
                        });
                lane.points.push(AutomationPointIr {
                    time: cur_tick,
                    value: f64::from(val) / 127.0,
                    raw_u32: Some(crate::ump::scale_7_to_32(val)),
                    shape: AutomationCurveShape::Linear,
                });
            }
            0xE0 => {
                let lsb = u16::from(first_data & 0x7F);
                let msb = u16::from(d2 & 0x7F);
                let pb14 = (msb << 7) | lsb;
                let lane = lanes
                    .entry((channel, 0xE0, None))
                    .or_insert_with(|| AutomationLaneIr {
                        id: format!("smf_t{track_idx}_ch{channel}_pb"),
                        target: AutomationTargetIr {
                            target_id: None,
                            track_id: None,
                            device_id: None,
                            param_id: None,
                            channel: Some(channel),
                            group: None,
                            cc: None,
                            rpn: None,
                            nrpn: None,
                            kind: AutomationTargetKind::ChannelPitchBend,
                        },
                        unit: None,
                        points: Vec::new(),
                    });
                lane.points.push(AutomationPointIr {
                    time: cur_tick,
                    value: (f64::from(pb14) - 8192.0) / 8192.0,
                    raw_u32: Some(crate::ump::scale_14_to_32(pb14)),
                    shape: AutomationCurveShape::Linear,
                });
            }
            0xD0 => {
                let val = first_data & 0x7F;
                let lane = lanes
                    .entry((channel, 0xD0, None))
                    .or_insert_with(|| AutomationLaneIr {
                        id: format!("smf_t{track_idx}_ch{channel}_cp"),
                        target: AutomationTargetIr {
                            target_id: None,
                            track_id: None,
                            device_id: None,
                            param_id: None,
                            channel: Some(channel),
                            group: None,
                            cc: None,
                            rpn: None,
                            nrpn: None,
                            kind: AutomationTargetKind::ChannelPressure,
                        },
                        unit: None,
                        points: Vec::new(),
                    });
                lane.points.push(AutomationPointIr {
                    time: cur_tick,
                    value: f64::from(val) / 127.0,
                    raw_u32: Some(crate::ump::scale_7_to_32(val)),
                    shape: AutomationCurveShape::Linear,
                });
            }
            0xC0 => {
                let prog = first_data & 0x7F;
                let lane = lanes
                    .entry((channel, 0xC0, None))
                    .or_insert_with(|| AutomationLaneIr {
                        id: format!("smf_t{track_idx}_ch{channel}_pc"),
                        target: AutomationTargetIr {
                            target_id: None,
                            track_id: None,
                            device_id: None,
                            param_id: None,
                            channel: Some(channel),
                            group: None,
                            cc: None,
                            rpn: None,
                            nrpn: None,
                            kind: AutomationTargetKind::ProgramChange,
                        },
                        unit: None,
                        points: Vec::new(),
                    });
                lane.points.push(AutomationPointIr {
                    time: cur_tick,
                    value: f64::from(prog),
                    raw_u32: Some(u32::from(prog)),
                    shape: AutomationCurveShape::Hold,
                });
            }
            0xA0 => {
                // Polyphonic key pressure stored in sidecar or note expression if active
                let key = first_data & 0x7F;
                let pressure = d2 & 0x7F;
                project.raw_midi_sidecar.push(RawMidiSidecar {
                    source_locator: format!("MTrk[{track_idx}].ch{channel}.k{key}@{}", cur_tick.0),
                    tick: cur_tick,
                    channel: Some(channel),
                    group: None,
                    kind: RawMidiKind::UnmappedUmp(0xA),
                    raw_bytes: vec![status, key, pressure],
                });
            }
            _ => {}
        }
    }

    let (end_tick, _) = convert_raw_tick(acc_tick, division, &options.timebase_policy);
    if !saw_eot {
        report.push(
            LossSeverity::Warning,
            LossDomain::Metadata,
            format!("MTrk[{track_idx}]"),
            "MTrk ended at EOF without Meta 0x2F EndOfTrack marker",
            "treated chunk EOF as track end",
        );
    }

    // Resolve dangling unclosed notes explicitly (never omit silently)
    for ((channel, key), mut queue) in active_notes {
        while let Some(pending) = queue.pop_front() {
            match options.dangling_note_policy {
                DanglingNotePolicy::CloseAtEndOfTrack => {
                    let closed = finalize_smf_note(
                        track_idx,
                        &mut note_seq,
                        pending,
                        end_tick,
                        0,
                        options.zero_length_policy,
                        report,
                    );
                    notes.push(closed);
                    report.push(
                        LossSeverity::Warning,
                        LossDomain::Note,
                        format!("MTrk[{track_idx}].ch{channel}.k{key}@{}", end_tick.0),
                        "dangling unclosed note at EndOfTrack/EOF",
                        "closed at EndOfTrack tick (CloseAtEndOfTrack)",
                    );
                }
                DanglingNotePolicy::Drop => {
                    report.push(
                        LossSeverity::Dropped,
                        LossDomain::Note,
                        format!(
                            "MTrk[{track_idx}].ch{channel}.k{key}@{}",
                            pending.start_tick.0
                        ),
                        "dangling unclosed note at EndOfTrack/EOF",
                        "dropped (DanglingNotePolicy::Drop)",
                    );
                }
            }
        }
    }

    notes.sort_by_key(|n| (n.start, n.key, n.channel));

    Ok(ParsedTrackData {
        name: track_name,
        end_tick,
        notes,
        lanes: lanes.into_values().collect(),
    })
}

fn finalize_smf_note(
    track_idx: usize,
    note_seq: &mut usize,
    pending: PendingSmfNote,
    end_tick: Tick,
    rel_vel: u8,
    zero_policy: ZeroLengthPolicy,
    report: &mut LossReport,
) -> NoteIr {
    let _ = pending.raw_start_tick;
    *note_seq += 1;
    let raw_len = end_tick.0.saturating_sub(pending.start_tick.0);
    let len = if raw_len <= 0 {
        match zero_policy {
            ZeroLengthPolicy::ClampToMinTick => {
                report.push(
                    LossSeverity::Approximated,
                    LossDomain::Note,
                    format!(
                        "MTrk[{track_idx}].ch{}.k{}@{}",
                        pending.channel, pending.key, pending.start_tick.0
                    ),
                    "zero-length note encountered in SMF",
                    "clamped to minimum 1 tick (ClampToMinTick)",
                );
                Tick(1)
            }
            ZeroLengthPolicy::PreserveZero => {
                report.push(
                    LossSeverity::Info,
                    LossDomain::Note,
                    format!(
                        "MTrk[{track_idx}].ch{}.k{}@{}",
                        pending.channel, pending.key, pending.start_tick.0
                    ),
                    "zero-length note encountered in SMF",
                    "preserved 0-tick duration in InterchangeIr (PreserveZero)",
                );
                Tick::ZERO
            }
        }
    } else {
        Tick(raw_len)
    };

    NoteIr {
        id: format!("smf_n_{track_idx}_{note_seq}"),
        start: pending.start_tick,
        length: len,
        key: pending.key,
        velocity_u16: crate::ump::scale_7_to_16(pending.velocity),
        release_velocity_u16: crate::ump::scale_7_to_16(rel_vel),
        attr_type: 0,
        attr_data: 0,
        pitch_7_9: None,
        channel: pending.channel,
        group: 0,
        expression_lanes: Vec::new(),
    }
}

fn handle_meta_event(
    track_idx: usize,
    cur_tick: Tick,
    meta_type: u8,
    data: &[u8],
    track_name: &mut Option<String>,
    project: &mut InterchangeProject,
    report: &mut LossReport,
) -> Result<()> {
    match meta_type {
        0x2F => Ok(()),
        0x51 => {
            if data.len() != 3 {
                return Err(InterchangeError::SmfFormat(format!(
                    "Meta 0x51 SetTempo expected 3 bytes, got {}",
                    data.len()
                )));
            }
            let us_per_qn =
                (u32::from(data[0]) << 16) | (u32::from(data[1]) << 8) | u32::from(data[2]);
            if us_per_qn == 0 {
                return Err(InterchangeError::SmfFormat(
                    "Meta 0x51 SetTempo microseconds per quarter note must be > 0".to_owned(),
                ));
            }
            let raw_milli =
                (60_000_000_000u64 / u64::from(us_per_qn)).min(u64::from(u32::MAX)) as u32;
            let (tempo, was_clamped) = MilliBpm::clamped(raw_milli);
            if was_clamped {
                report.push(
                    LossSeverity::Approximated,
                    LossDomain::Timebase,
                    format!("MTrk[{track_idx}].meta51@{}", cur_tick.0),
                    format!("tempo {raw_milli} milli-BPM outside Purloom bounds"),
                    format!("clamped to {} milli-BPM", tempo.0),
                );
            }
            project.transport.tempo_points.push(TempoPoint {
                tick: cur_tick,
                tempo,
            });
            Ok(())
        }
        0x58 => {
            if data.len() != 4 {
                return Err(InterchangeError::SmfFormat(format!(
                    "Meta 0x58 TimeSignature expected 4 bytes, got {}",
                    data.len()
                )));
            }
            let nn = data[0];
            let dd = data[1];
            let denom = if dd <= 5 { 1u8 << dd } else { 0 };
            if nn == 0 || denom == 0 {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Timebase,
                    format!("MTrk[{track_idx}].meta58@{}", cur_tick.0),
                    format!("unsupported time signature {nn}/2^{dd}"),
                    "dropped invalid time signature",
                );
                return Ok(());
            }
            project.transport.time_signatures.push(TimeSigPoint {
                tick: cur_tick,
                meter: Meter {
                    numerator: nn,
                    denominator: denom,
                },
            });
            Ok(())
        }
        0x59 => {
            if data.len() != 2 {
                return Err(InterchangeError::SmfFormat(format!(
                    "Meta 0x59 KeySignature expected 2 bytes, got {}",
                    data.len()
                )));
            }
            let fifths = data[0] as i8;
            let mode = data[1];
            project.transport.key_signatures.push(KeySigPoint {
                tick: cur_tick,
                fifths,
                mode,
            });
            Ok(())
        }
        0x01..=0x07 => {
            let text = decode_midi_text(data, track_idx, meta_type, cur_tick, report);
            match meta_type {
                0x03 => {
                    if track_name.is_none() {
                        *track_name = Some(text);
                    }
                }
                0x06 => {
                    project.transport.markers.push(MarkerIr {
                        tick: cur_tick,
                        name: text,
                        color: None,
                    });
                }
                0x02 => {
                    if project.metadata.copyright.is_none() {
                        project.metadata.copyright = Some(text);
                    }
                }
                0x01 => {
                    if project.metadata.comment.is_none() {
                        project.metadata.comment = Some(text);
                    }
                }
                _ => {}
            }
            Ok(())
        }
        other => {
            project.raw_midi_sidecar.push(RawMidiSidecar {
                source_locator: format!("MTrk[{track_idx}].meta({other:#04x})@{}", cur_tick.0),
                tick: cur_tick,
                channel: None,
                group: None,
                kind: RawMidiKind::Meta(other),
                raw_bytes: data.to_vec(),
            });
            report.push(
                LossSeverity::Info,
                LossDomain::Metadata,
                format!("MTrk[{track_idx}].meta({other:#04x})@{}", cur_tick.0),
                format!("unmapped SMF Meta event {other:#04x} preserved in RawMidiSidecar"),
                "RawMidiSidecar",
            );
            Ok(())
        }
    }
}

fn decode_midi_text(
    data: &[u8],
    track_idx: usize,
    meta_type: u8,
    cur_tick: Tick,
    report: &mut LossReport,
) -> String {
    match std::str::from_utf8(data) {
        Ok(s) => s.to_owned(),
        Err(_) => {
            report.push(
                LossSeverity::Info,
                LossDomain::Metadata,
                format!("MTrk[{track_idx}].meta({meta_type:#04x})@{}", cur_tick.0),
                "non-UTF-8 SMF text event decoded via ISO-8859-1 fallback",
                "Latin-1 byte-to-char mapping",
            );
            data.iter().map(|&b| char::from(b)).collect()
        }
    }
}

pub fn read_smf_vlq(data: &[u8], pos: &mut usize, track_idx: usize) -> Result<u32> {
    let mut value: u32 = 0;
    for byte_idx in 0..4 {
        let b = *data.get(*pos).ok_or_else(|| {
            InterchangeError::MalformedVlq(format!("truncated VLQ in MTrk {track_idx}"))
        })?;
        *pos += 1;
        value = (value << 7) | u32::from(b & 0x7F);
        if (b & 0x80) == 0 {
            return Ok(value);
        }
        if byte_idx == 3 {
            return Err(InterchangeError::MalformedVlq(format!(
                "VLQ exceeds 4-byte SMF 1.0 limit in MTrk {track_idx}"
            )));
        }
    }
    unreachable!()
}

pub fn write_smf_vlq(mut value: u32, out: &mut Vec<u8>) -> Result<()> {
    if value > 0x0FFF_FFFF {
        return Err(InterchangeError::MalformedVlq(format!(
            "delta {value} exceeds 28-bit SMF VLQ cap 0x0FFFFFFF"
        )));
    }
    let mut buf = [0u8; 4];
    let mut idx = 0usize;
    buf[idx] = (value & 0x7F) as u8;
    idx += 1;
    value >>= 7;
    while value > 0 {
        buf[idx] = ((value & 0x7F) as u8) | 0x80;
        idx += 1;
        value >>= 7;
    }
    for i in (0..idx).rev() {
        out.push(buf[i]);
    }
    Ok(())
}

pub fn convert_ppq_tick_u128(raw_tick: u64, src_ppq: u16) -> (Tick, bool) {
    let num = u128::from(raw_tick) * u128::from(PPQ as u64);
    let den = u128::from(src_ppq);
    let quot = num / den;
    let rem = num % den;
    let rounded = if rem * 2 >= den { quot + 1 } else { quot };
    (Tick(rounded.min(i64::MAX as u128) as i64), rem == 0)
}

fn convert_raw_tick(raw_tick: u64, division: SmfDivision, policy: &TimebasePolicy) -> (Tick, bool) {
    match division {
        SmfDivision::Ppq(src_ppq) => convert_ppq_tick_u128(raw_tick, src_ppq),
        SmfDivision::Smpte {
            fps_num,
            fps_den,
            subframes,
            ..
        } => {
            // time_seconds = raw_tick * fps_den / (fps_num * subframes)
            let ticks_per_sec_den = u128::from(fps_num) * u128::from(subframes);
            match policy {
                TimebasePolicy::RejectSmpte => (Tick::ZERO, false),
                TimebasePolicy::FixedBpm(milli_bpm) => {
                    // tick_960 = seconds * (milli_bpm / 60_000) * 960
                    let num = u128::from(raw_tick)
                        * u128::from(fps_den)
                        * u128::from(*milli_bpm)
                        * u128::from(PPQ as u64);
                    let den = ticks_per_sec_den * 60_000u128;
                    let quot = num / den;
                    let rem = num % den;
                    let rounded = if rem * 2 >= den { quot + 1 } else { quot };
                    (Tick(rounded.min(i64::MAX as u128) as i64), true)
                }
                TimebasePolicy::ProjectTempoMap(points) => {
                    let target_sec = (raw_tick as f64 * fps_den as f64) / ticks_per_sec_den as f64;
                    let tick = seconds_to_tick_piecewise(target_sec, points);
                    (tick, true)
                }
            }
        }
    }
}

fn seconds_to_tick_piecewise(target_sec: f64, points: &[TempoPoint]) -> Tick {
    if target_sec <= 0.0 {
        return Tick::ZERO;
    }
    let mut sorted: Vec<&TempoPoint> = points.iter().collect();
    sorted.sort_by_key(|p| p.tick);

    let mut cur_tick: i64 = 0;
    let mut cur_milli_bpm: u32 = sorted
        .first()
        .filter(|p| p.tick.0 <= 0)
        .map(|p| p.tempo.0)
        .unwrap_or(120_000);
    let mut remaining_sec = target_sec;

    for pt in sorted {
        if pt.tick.0 <= cur_tick {
            cur_milli_bpm = pt.tempo.0;
            continue;
        }
        let seg_ticks = (pt.tick.0 - cur_tick) as f64;
        let ticks_per_sec = (f64::from(cur_milli_bpm) / 60_000.0) * (PPQ as f64);
        let seg_sec = seg_ticks / ticks_per_sec;
        if remaining_sec <= seg_sec {
            let delta_ticks = (remaining_sec * ticks_per_sec).round() as i64;
            return Tick(cur_tick.saturating_add(delta_ticks));
        }
        remaining_sec -= seg_sec;
        cur_tick = pt.tick.0;
        cur_milli_bpm = pt.tempo.0;
    }

    let ticks_per_sec = (f64::from(cur_milli_bpm) / 60_000.0) * (PPQ as f64);
    let delta_ticks = (remaining_sec * ticks_per_sec).round() as i64;
    Tick(cur_tick.saturating_add(delta_ticks))
}

pub fn export_smf(
    project: &InterchangeProject,
    options: &SmfExportOptions,
) -> Result<(Vec<u8>, LossReport)> {
    let mut report = LossReport::new();
    if options.format > 2 {
        return Err(InterchangeError::SmfFormat(format!(
            "unsupported SMF export format {}",
            options.format
        )));
    }
    if options.target_ppq == 0 || options.target_ppq > 0x7FFF {
        return Err(InterchangeError::SmfFormat(format!(
            "invalid SMF target PPQ {}",
            options.target_ppq
        )));
    }

    let mut track_chunks: Vec<Vec<u8>> = Vec::new();
    let mut quantized_notes = 0usize;
    let mut dropped_expressions = 0usize;
    let mut dropped_pitch_7_9 = 0usize;

    let scale_tick = |t: Tick| -> u64 {
        let non_neg = t.0.max(0) as u128;
        let scaled = (non_neg * u128::from(options.target_ppq) + u128::from(PPQ as u64 / 2))
            / u128::from(PPQ as u64);
        scaled as u64
    };

    // Build global meta events
    let mut global_events: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    if let Some(title) = &project.metadata.title {
        let mut ev = vec![0xFF, 0x03];
        write_smf_vlq(title.len() as u32, &mut ev)?;
        ev.extend_from_slice(title.as_bytes());
        global_events.push((0, 0, ev));
    }
    for tp in &project.transport.tempo_points {
        let us_per_qn = (60_000_000_000u64 / u64::from(tp.tempo.0.max(1))) as u32;
        let b = us_per_qn.to_be_bytes();
        global_events.push((
            scale_tick(tp.tick),
            1,
            vec![0xFF, 0x51, 0x03, b[1], b[2], b[3]],
        ));
    }
    for ts in &project.transport.time_signatures {
        let dd = ts.meter.denominator.trailing_zeros() as u8;
        global_events.push((
            scale_tick(ts.tick),
            1,
            vec![0xFF, 0x58, 0x04, ts.meter.numerator, dd, 24, 8],
        ));
    }
    for ks in &project.transport.key_signatures {
        global_events.push((
            scale_tick(ks.tick),
            1,
            vec![0xFF, 0x59, 0x02, ks.fifths as u8, ks.mode],
        ));
    }
    for m in &project.transport.markers {
        let mut ev = vec![0xFF, 0x06];
        write_smf_vlq(m.name.len() as u32, &mut ev)?;
        ev.extend_from_slice(m.name.as_bytes());
        global_events.push((scale_tick(m.tick), 2, ev));
    }

    if options.format == 1 {
        track_chunks.push(encode_mtrk(&mut global_events)?);
    }

    let mut per_track_events: Vec<Vec<(u64, u8, Vec<u8>)>> = Vec::new();
    for trk in &project.tracks {
        let mut evs = Vec::new();
        if options.format != 0 {
            let mut name_ev = vec![0xFF, 0x03];
            write_smf_vlq(trk.name.len() as u32, &mut name_ev)?;
            name_ev.extend_from_slice(trk.name.as_bytes());
            evs.push((0u64, 0u8, name_ev));
        }

        for clip in &trk.clips {
            collect_clip_smf_events(
                clip,
                &scale_tick,
                &mut evs,
                &mut quantized_notes,
                &mut dropped_expressions,
                &mut dropped_pitch_7_9,
            );
        }
        for lane in &trk.automation_lanes {
            collect_lane_smf_events(lane, &scale_tick, &mut evs, &mut report);
        }

        if options.format == 0 {
            global_events.extend(evs);
        } else {
            per_track_events.push(evs);
        }
    }

    if options.format == 0 {
        track_chunks.push(encode_mtrk(&mut global_events)?);
    } else {
        if per_track_events.is_empty() && track_chunks.is_empty() {
            per_track_events.push(Vec::new());
        }
        for mut evs in per_track_events {
            track_chunks.push(encode_mtrk(&mut evs)?);
        }
    }

    if quantized_notes > 0 {
        report.push(
            LossSeverity::Approximated,
            LossDomain::Note,
            "smf.export",
            format!("{quantized_notes} note velocity value(s) quantized from 16-bit to 7-bit SMF"),
            "M2-104-UM 16->7 bit scaling",
        );
    }
    if dropped_expressions > 0 {
        report.push(
            LossSeverity::Dropped,
            LossDomain::Expression,
            "smf.export",
            format!("{dropped_expressions} per-note expression lane(s) unsupported in SMF 1.0"),
            "omitted per-note expression curves",
        );
    }
    if dropped_pitch_7_9 > 0 {
        report.push(
            LossSeverity::Dropped,
            LossDomain::Note,
            "smf.export",
            format!(
                "{dropped_pitch_7_9} Pitch 7.9 microtuning attribute(s) unsupported in SMF 1.0"
            ),
            "emitted base 7-bit MIDI key",
        );
    }

    let ntrks = u16::try_from(track_chunks.len())
        .map_err(|_| InterchangeError::SmfFormat("too many tracks for SMF header".to_owned()))?;
    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&options.format.to_be_bytes());
    out.extend_from_slice(&ntrks.to_be_bytes());
    out.extend_from_slice(&options.target_ppq.to_be_bytes());
    for chunk in track_chunks {
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
        out.extend_from_slice(&chunk);
    }

    Ok((out, report))
}

fn collect_clip_smf_events<F: Fn(Tick) -> u64>(
    clip: &ClipIr,
    scale_tick: &F,
    evs: &mut Vec<(u64, u8, Vec<u8>)>,
    quantized_notes: &mut usize,
    dropped_expressions: &mut usize,
    dropped_pitch_7_9: &mut usize,
) {
    match &clip.content {
        ClipContent::Notes { notes, automation } => {
            for n in notes {
                if n.pitch_7_9.is_some() {
                    *dropped_pitch_7_9 += 1;
                }
                if !n.expression_lanes.is_empty() {
                    *dropped_expressions += n.expression_lanes.len();
                }
                let v7 = crate::ump::scale_16_to_7_velocity(n.velocity_u16);
                let rel7 = crate::ump::scale_16_to_7_release(n.release_velocity_u16);
                if crate::ump::scale_7_to_16(v7) != n.velocity_u16 {
                    *quantized_notes += 1;
                }
                let ch = n.channel & 0x0F;
                let k = n.key & 0x7F;
                let s_tick = scale_tick(n.start);
                let e_tick = scale_tick(Tick(n.start.0.saturating_add(n.length.0)));
                evs.push((s_tick, 4, vec![0x90 | ch, k, v7]));
                evs.push((e_tick, 3, vec![0x80 | ch, k, rel7]));
            }
            for lane in automation {
                let mut dummy = LossReport::new();
                collect_lane_smf_events(lane, scale_tick, evs, &mut dummy);
            }
        }
        ClipContent::Container(children) => {
            for child in children {
                collect_clip_smf_events(
                    child,
                    scale_tick,
                    evs,
                    quantized_notes,
                    dropped_expressions,
                    dropped_pitch_7_9,
                );
            }
        }
        ClipContent::Audio(_) | ClipContent::Empty => {}
    }
}

fn collect_lane_smf_events<F: Fn(Tick) -> u64>(
    lane: &AutomationLaneIr,
    scale_tick: &F,
    evs: &mut Vec<(u64, u8, Vec<u8>)>,
    report: &mut LossReport,
) {
    let ch = lane.target.channel.unwrap_or(0) & 0x0F;
    match lane.target.kind {
        AutomationTargetKind::ControlChange => {
            let cc = lane.target.cc.unwrap_or(1) & 0x7F;
            for pt in &lane.points {
                let v7 = pt
                    .raw_u32
                    .map(crate::ump::scale_32_to_7)
                    .unwrap_or_else(|| (pt.value.clamp(0.0, 1.0) * 127.0).round() as u8);
                evs.push((scale_tick(pt.time), 2, vec![0xB0 | ch, cc, v7 & 0x7F]));
            }
        }
        AutomationTargetKind::ChannelPitchBend => {
            for pt in &lane.points {
                let v14 = pt
                    .raw_u32
                    .map(crate::ump::scale_32_to_14)
                    .unwrap_or_else(|| {
                        ((pt.value.clamp(-1.0, 1.0) * 8191.0) + 8192.0).round() as u16
                    });
                let lsb = (v14 & 0x7F) as u8;
                let msb = ((v14 >> 7) & 0x7F) as u8;
                evs.push((scale_tick(pt.time), 2, vec![0xE0 | ch, lsb, msb]));
            }
        }
        AutomationTargetKind::ChannelPressure => {
            for pt in &lane.points {
                let v7 = pt
                    .raw_u32
                    .map(crate::ump::scale_32_to_7)
                    .unwrap_or_else(|| (pt.value.clamp(0.0, 1.0) * 127.0).round() as u8);
                evs.push((scale_tick(pt.time), 2, vec![0xD0 | ch, v7 & 0x7F]));
            }
        }
        AutomationTargetKind::ProgramChange => {
            for pt in &lane.points {
                let prog = (pt.value.round() as u8) & 0x7F;
                evs.push((scale_tick(pt.time), 2, vec![0xC0 | ch, prog]));
            }
        }
        _ => {
            if !lane.points.is_empty() {
                report.push(
                    LossSeverity::Dropped,
                    LossDomain::Automation,
                    &lane.id,
                    format!(
                        "automation target {:?} not representable as standard SMF lane",
                        lane.target.kind
                    ),
                    "omitted automation lane from SMF export",
                );
            }
        }
    }
}

fn encode_mtrk(events: &mut [(u64, u8, Vec<u8>)]) -> Result<Vec<u8>> {
    events.sort_by_key(|(tick, prio, _)| (*tick, *prio));
    let mut out = Vec::new();
    let mut prev_tick = 0u64;
    for (tick, _, data) in events.iter() {
        let delta = tick.saturating_sub(prev_tick);
        prev_tick = *tick;
        let delta32 = u32::try_from(delta).map_err(|_| {
            InterchangeError::MalformedVlq("SMF export delta exceeds u32".to_owned())
        })?;
        write_smf_vlq(delta32, &mut out)?;
        out.extend_from_slice(data);
    }
    write_smf_vlq(0, &mut out)?;
    out.extend_from_slice(&[0xFF, 0x2F, 0x00]);
    Ok(out)
}
