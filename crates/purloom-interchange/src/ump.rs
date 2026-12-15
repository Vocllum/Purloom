use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::error::{InterchangeError, Result};
use crate::ir::{
    ApplicationInfo, AutomationCurveShape, AutomationLaneIr, AutomationPointIr, AutomationTargetIr,
    AutomationTargetKind, ChannelIr, ClipContent, ClipIr, DeviceProfile, DeviceProfileParam,
    DeviceProfilePreset, InterchangeProject, NoteExpressionKind, NoteExpressionLane,
    NoteExpressionPoint, NoteIr, Pitch7_9, RawMidiKind, RawMidiSidecar, Tick, TrackIr, TrackKind,
};
use crate::loss::{LossDomain, LossReport, LossSeverity};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UmpEvent {
    pub tick: Tick,
    pub words: Vec<u32>,
}

impl UmpEvent {
    pub fn new(tick: Tick, words: Vec<u32>) -> Self {
        Self { tick, words }
    }
}

pub fn ump_word_count(mt: u8) -> usize {
    match mt & 0x0F {
        0x0 | 0x1 | 0x2 | 0x6 | 0x7 => 1,
        0x3 | 0x4 | 0x8 | 0x9 | 0xA => 2,
        0xB | 0xC => 3,
        0x5 | 0xD | 0xE | 0xF => 4,
        _ => unreachable!(),
    }
}

/// M2-104-UM Appendix D.3 min-center-max bit-scaling: 7-bit -> 16-bit.
pub fn scale_7_to_16(v: u8) -> u16 {
    let v7 = u16::from(v & 0x7F);
    if v7 <= 0x40 {
        v7 << 9
    } else {
        let repeat = v7 & 0x3F;
        (v7 << 9) | (repeat << 3) | (repeat >> 3)
    }
}

/// M2-104-UM min-center-max bit-scaling: 7-bit -> 32-bit.
pub fn scale_7_to_32(v: u8) -> u32 {
    let v7 = u32::from(v & 0x7F);
    if v7 <= 0x40 {
        v7 << 25
    } else {
        let repeat = v7 & 0x3F;
        (v7 << 25) | (repeat << 19) | (repeat << 13) | (repeat << 7) | (repeat << 1) | (repeat >> 5)
    }
}

/// M2-104-UM min-center-max bit-scaling: 14-bit -> 32-bit.
pub fn scale_14_to_32(v: u16) -> u32 {
    let v14 = u32::from(v & 0x3FFF);
    if v14 <= 0x2000 {
        v14 << 18
    } else {
        let repeat = v14 & 0x1FFF;
        (v14 << 18) | (repeat << 5) | (repeat >> 8)
    }
}

/// M2-104-UM down-scaling: 16-bit Note-On velocity -> 7-bit (non-zero never maps to 0).
pub fn scale_16_to_7_velocity(v: u16) -> u8 {
    if v == 0 {
        0
    } else {
        ((v >> 9) as u8).max(1)
    }
}

pub fn scale_16_to_7_release(v: u16) -> u8 {
    (v >> 9) as u8
}

pub fn scale_32_to_7(v: u32) -> u8 {
    (v >> 25) as u8
}

pub fn scale_32_to_14(v: u32) -> u16 {
    (v >> 18) as u16
}

#[derive(Debug, Clone)]
struct ActiveUmpNote {
    note: NoteIr,
}

pub fn import_ump_bytes(bytes: &[u8]) -> Result<(InterchangeProject, LossReport)> {
    if bytes.len() % 4 != 0 {
        return Err(InterchangeError::UmpTruncated(format!(
            "UMP byte stream length {} is not 32-bit word aligned",
            bytes.len()
        )));
    }
    let words: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    import_ump_words(&words)
}

pub fn import_ump_words(words: &[u32]) -> Result<(InterchangeProject, LossReport)> {
    let mut events = Vec::new();
    let mut idx = 0usize;
    let mut cur_tick = Tick::ZERO;
    while idx < words.len() {
        let w0 = words[idx];
        let mt = (w0 >> 28) as u8;
        let len = ump_word_count(mt);
        if idx + len > words.len() {
            return Err(InterchangeError::UmpTruncated(format!(
                "UMP packet mt={mt:#x} at word {idx} requires {len} words, only {} remain",
                words.len() - idx
            )));
        }
        if mt == 0x0 {
            let status = ((w0 >> 20) & 0x0F) as u8;
            if status == 0x4 {
                // Delta Clockstamp (20-bit ticks in lower 20 bits)
                let delta = i64::from(w0 & 0x000F_FFFF);
                cur_tick = Tick(cur_tick.0.saturating_add(delta));
            }
        }
        events.push(UmpEvent {
            tick: cur_tick,
            words: words[idx..idx + len].to_vec(),
        });
        idx += len;
    }
    import_ump_events(&events)
}

pub fn import_ump_events(events: &[UmpEvent]) -> Result<(InterchangeProject, LossReport)> {
    let mut report = LossReport::new();
    let mut project = InterchangeProject {
        application: ApplicationInfo {
            name: "MIDI 2.0 UMP Import".to_owned(),
            version: "M2-104-UM".to_owned(),
        },
        ..InterchangeProject::default()
    };

    // Active notes keyed by (group, channel, key)
    let mut active_notes: BTreeMap<(u8, u8, u8), VecDeque<ActiveUmpNote>> = BTreeMap::new();
    let mut completed_notes: BTreeMap<(u8, u8), Vec<NoteIr>> = BTreeMap::new();
    let mut lanes: BTreeMap<(u8, u8, String), AutomationLaneIr> = BTreeMap::new();
    let mut sysex7_bufs: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    let mut sysex8_bufs: BTreeMap<(u8, u8), Vec<u8>> = BTreeMap::new();
    let mut note_seq = 0usize;
    let mut max_tick = Tick::ZERO;

    for ev in events {
        if ev.tick > max_tick {
            max_tick = ev.tick;
        }
        if ev.words.is_empty() {
            return Err(InterchangeError::UmpTruncated(
                "empty UMP event packet".to_owned(),
            ));
        }
        let w0 = ev.words[0];
        let mt = (w0 >> 28) as u8;
        let expected = ump_word_count(mt);
        if ev.words.len() != expected {
            return Err(InterchangeError::UmpTruncated(format!(
                "UMP mt={mt:#x} expected {expected} words, got {}",
                ev.words.len()
            )));
        }
        let group = ((w0 >> 24) & 0x0F) as u8;

        match mt {
            0x0 | 0x1 => {
                // Utility / System messages: non-musical timing/sync
            }
            0x2 => {
                // MIDI 1.0 Channel Voice in UMP (32-bit)
                let status = ((w0 >> 20) & 0x0F) as u8;
                let channel = ((w0 >> 16) & 0x0F) as u8;
                let d1 = ((w0 >> 8) & 0x7F) as u8;
                let d2 = (w0 & 0x7F) as u8;
                match status {
                    0x9 if d2 > 0 => {
                        note_seq += 1;
                        let note = NoteIr {
                            id: format!("ump_n_{note_seq}"),
                            start: ev.tick,
                            length: Tick(1),
                            key: d1,
                            velocity_u16: scale_7_to_16(d2),
                            release_velocity_u16: 0,
                            attr_type: 0,
                            attr_data: 0,
                            pitch_7_9: None,
                            channel,
                            group,
                            expression_lanes: Vec::new(),
                        };
                        active_notes
                            .entry((group, channel, d1))
                            .or_default()
                            .push_back(ActiveUmpNote { note });
                    }
                    0x8 | 0x9 => {
                        let rel = if status == 0x8 { scale_7_to_16(d2) } else { 0 };
                        if let Some(mut active) = active_notes
                            .entry((group, channel, d1))
                            .or_default()
                            .pop_front()
                        {
                            let dur = ev.tick.0.saturating_sub(active.note.start.0).max(1);
                            active.note.length = Tick(dur);
                            active.note.release_velocity_u16 = rel;
                            completed_notes
                                .entry((group, channel))
                                .or_default()
                                .push(active.note);
                        } else {
                            report.push(
                                LossSeverity::Dropped,
                                LossDomain::Note,
                                format!("UMP.mt2.g{group}.ch{channel}.k{d1}@{}", ev.tick.0),
                                "orphan MIDI 1.0 NoteOff in UMP stream",
                                "ignored orphan NoteOff",
                            );
                        }
                    }
                    0xB => {
                        let key_id = format!("cc_{d1}");
                        let lane = lanes
                            .entry((group, channel, key_id.clone()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_{key_id}"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: Some(d1),
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ControlChange,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(d2) / 127.0,
                            raw_u32: Some(scale_7_to_32(d2)),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0xE => {
                        let pb14 = (u16::from(d2) << 7) | u16::from(d1);
                        let lane = lanes
                            .entry((group, channel, "pb".to_owned()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_pb"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ChannelPitchBend,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: (f64::from(pb14) - 8192.0) / 8192.0,
                            raw_u32: Some(scale_14_to_32(pb14)),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0xD => {
                        let lane = lanes
                            .entry((group, channel, "cp".to_owned()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_cp"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ChannelPressure,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(d1) / 127.0,
                            raw_u32: Some(scale_7_to_32(d1)),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0xC => {
                        let lane = lanes
                            .entry((group, channel, "pc".to_owned()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_pc"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ProgramChange,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(d1),
                            raw_u32: Some(u32::from(d1)),
                            shape: AutomationCurveShape::Hold,
                        });
                    }
                    _ => {}
                }
            }
            0x4 => {
                // MIDI 2.0 Channel Voice (64-bit)
                let status = ((w0 >> 20) & 0x0F) as u8;
                let channel = ((w0 >> 16) & 0x0F) as u8;
                let byte2 = ((w0 >> 8) & 0xFF) as u8;
                let byte3 = (w0 & 0xFF) as u8;
                let w1 = ev.words[1];

                match status {
                    0x9 => {
                        // Note On: velocity == 0 is valid zero-velocity Note On in MIDI 2.0!
                        let key = byte2 & 0x7F;
                        let attr_type = byte3;
                        let velocity_u16 = (w1 >> 16) as u16;
                        let attr_data = (w1 & 0xFFFF) as u16;
                        let pitch_7_9 = if attr_type == 0x03 {
                            Some(Pitch7_9::from_raw(attr_data))
                        } else {
                            None
                        };
                        note_seq += 1;
                        let note = NoteIr {
                            id: format!("ump_n_{note_seq}"),
                            start: ev.tick,
                            length: Tick(1),
                            key,
                            velocity_u16,
                            release_velocity_u16: 0,
                            attr_type,
                            attr_data,
                            pitch_7_9,
                            channel,
                            group,
                            expression_lanes: Vec::new(),
                        };
                        active_notes
                            .entry((group, channel, key))
                            .or_default()
                            .push_back(ActiveUmpNote { note });
                    }
                    0x8 => {
                        let key = byte2 & 0x7F;
                        let rel_vel = (w1 >> 16) as u16;
                        if let Some(mut active) = active_notes
                            .entry((group, channel, key))
                            .or_default()
                            .pop_front()
                        {
                            let dur = ev.tick.0.saturating_sub(active.note.start.0).max(1);
                            active.note.length = Tick(dur);
                            active.note.release_velocity_u16 = rel_vel;
                            completed_notes
                                .entry((group, channel))
                                .or_default()
                                .push(active.note);
                        } else {
                            report.push(
                                LossSeverity::Dropped,
                                LossDomain::Note,
                                format!("UMP.mt4.g{group}.ch{channel}.k{key}@{}", ev.tick.0),
                                "orphan MIDI 2.0 NoteOff",
                                "ignored orphan NoteOff",
                            );
                        }
                    }
                    0x0 | 0x1 | 0x6 | 0xA => {
                        let key = byte2 & 0x7F;
                        let kind = match status {
                            0x0 => NoteExpressionKind::RegisteredPerNoteController(byte3),
                            0x1 => NoteExpressionKind::AssignablePerNoteController(byte3),
                            0x6 => NoteExpressionKind::PerNotePitchBend,
                            0xA => NoteExpressionKind::PolyPressure,
                            _ => unreachable!(),
                        };
                        let normalized = if status == 0x6 {
                            (f64::from(w1) - 2_147_483_648.0) / 2_147_483_648.0
                        } else {
                            f64::from(w1) / f64::from(u32::MAX)
                        };
                        if let Some(active) = active_notes
                            .get_mut(&(group, channel, key))
                            .and_then(|q| q.back_mut())
                        {
                            let offset = Tick(ev.tick.0.saturating_sub(active.note.start.0));
                            push_note_expr_point(
                                &mut active.note.expression_lanes,
                                kind,
                                offset,
                                w1,
                                normalized,
                            );
                        } else {
                            report.push(
                                LossSeverity::Dropped,
                                LossDomain::Expression,
                                format!("UMP.mt4.g{group}.ch{channel}.k{key}@{}", ev.tick.0),
                                format!("per-note expression {kind:?} arrived with no active note"),
                                "dropped orphan per-note expression",
                            );
                        }
                    }
                    0xF => {
                        // Per-Note Management (D=bit 1 detach, S=bit 0 reset)
                        let key = byte2 & 0x7F;
                        let detach = (byte3 & 0x02) != 0;
                        if detach {
                            if let Some(mut active) = active_notes
                                .entry((group, channel, key))
                                .or_default()
                                .pop_front()
                            {
                                let dur = ev.tick.0.saturating_sub(active.note.start.0).max(1);
                                active.note.length = Tick(dur);
                                completed_notes
                                    .entry((group, channel))
                                    .or_default()
                                    .push(active.note);
                            }
                        }
                    }
                    0xB => {
                        let cc = byte2 & 0x7F;
                        let key_id = format!("cc_{cc}");
                        let lane = lanes
                            .entry((group, channel, key_id.clone()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_{key_id}"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: Some(cc),
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ControlChange,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(w1) / f64::from(u32::MAX),
                            raw_u32: Some(w1),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0xE => {
                        let lane = lanes
                            .entry((group, channel, "pb".to_owned()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_pb"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ChannelPitchBend,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: (f64::from(w1) - 2_147_483_648.0) / 2_147_483_648.0,
                            raw_u32: Some(w1),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0xD => {
                        let lane = lanes
                            .entry((group, channel, "cp".to_owned()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_cp"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ChannelPressure,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(w1) / f64::from(u32::MAX),
                            raw_u32: Some(w1),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0x2 | 0x3 => {
                        let bank = u16::from(byte2 & 0x7F);
                        let index = u16::from(byte3 & 0x7F);
                        let combined = (bank << 7) | index;
                        let is_rpn = status == 0x2;
                        let key_id = if is_rpn {
                            format!("rpn_{combined}")
                        } else {
                            format!("nrpn_{combined}")
                        };
                        let lane = lanes
                            .entry((group, channel, key_id.clone()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_{key_id}"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: is_rpn.then_some(combined),
                                    nrpn: (!is_rpn).then_some(combined),
                                    kind: if is_rpn {
                                        AutomationTargetKind::Rpn
                                    } else {
                                        AutomationTargetKind::Nrpn
                                    },
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(w1) / f64::from(u32::MAX),
                            raw_u32: Some(w1),
                            shape: AutomationCurveShape::Linear,
                        });
                    }
                    0xC => {
                        let prog = ((w1 >> 24) & 0x7F) as u8;
                        let lane = lanes
                            .entry((group, channel, "pc".to_owned()))
                            .or_insert_with(|| AutomationLaneIr {
                                id: format!("ump_g{group}_ch{channel}_pc"),
                                target: AutomationTargetIr {
                                    target_id: None,
                                    track_id: None,
                                    device_id: None,
                                    param_id: None,
                                    channel: Some(channel),
                                    group: Some(group),
                                    cc: None,
                                    rpn: None,
                                    nrpn: None,
                                    kind: AutomationTargetKind::ProgramChange,
                                },
                                unit: None,
                                points: Vec::new(),
                            });
                        lane.points.push(AutomationPointIr {
                            time: ev.tick,
                            value: f64::from(prog),
                            raw_u32: Some(w1),
                            shape: AutomationCurveShape::Hold,
                        });
                    }
                    other => {
                        project.raw_midi_sidecar.push(RawMidiSidecar {
                            source_locator: format!("UMP.mt4.status({other:#x})@{}", ev.tick.0),
                            tick: ev.tick,
                            channel: Some(channel),
                            group: Some(group),
                            kind: RawMidiKind::UnmappedUmp(other),
                            raw_bytes: words_to_be_bytes(&ev.words),
                        });
                    }
                }
            }
            0x3 => {
                // SysEx7 (64-bit)
                let status = ((w0 >> 20) & 0x0F) as u8;
                let num_bytes = ((w0 >> 16) & 0x0F) as usize;
                if num_bytes > 6 {
                    return Err(InterchangeError::UmpInvalid(format!(
                        "SysEx7 packet declares {num_bytes} bytes (> 6)"
                    )));
                }
                let w1 = ev.words[1];
                let payload_all = [
                    ((w0 >> 8) & 0xFF) as u8,
                    (w0 & 0xFF) as u8,
                    ((w1 >> 24) & 0xFF) as u8,
                    ((w1 >> 16) & 0xFF) as u8,
                    ((w1 >> 8) & 0xFF) as u8,
                    (w1 & 0xFF) as u8,
                ];
                let slice = &payload_all[..num_bytes];
                let finished =
                    reassemble_sysex(status, slice, sysex7_bufs.entry(group).or_default())?;
                if let Some(complete) = finished {
                    handle_completed_sysex(
                        group,
                        ev.tick,
                        RawMidiKind::SysEx7,
                        complete,
                        &mut project,
                        &mut report,
                    )?;
                }
            }
            0x5 => {
                // SysEx8 / Mixed Data Set (128-bit)
                let status = ((w0 >> 20) & 0x0F) as u8;
                let num_bytes = ((w0 >> 16) & 0x0F) as usize;
                let stream_id = ((w0 >> 8) & 0xFF) as u8;
                if !(1..=14).contains(&num_bytes) {
                    return Err(InterchangeError::UmpInvalid(format!(
                        "SysEx8 packet declares {num_bytes} bytes (valid 1..=14)"
                    )));
                }
                let payload_len = num_bytes - 1;
                let payload_all = [
                    (w0 & 0xFF) as u8,
                    ((ev.words[1] >> 24) & 0xFF) as u8,
                    ((ev.words[1] >> 16) & 0xFF) as u8,
                    ((ev.words[1] >> 8) & 0xFF) as u8,
                    (ev.words[1] & 0xFF) as u8,
                    ((ev.words[2] >> 24) & 0xFF) as u8,
                    ((ev.words[2] >> 16) & 0xFF) as u8,
                    ((ev.words[2] >> 8) & 0xFF) as u8,
                    (ev.words[2] & 0xFF) as u8,
                    ((ev.words[3] >> 24) & 0xFF) as u8,
                    ((ev.words[3] >> 16) & 0xFF) as u8,
                    ((ev.words[3] >> 8) & 0xFF) as u8,
                    (ev.words[3] & 0xFF) as u8,
                ];
                let slice = &payload_all[..payload_len];
                if status <= 0x3 {
                    let finished = reassemble_sysex(
                        status,
                        slice,
                        sysex8_bufs.entry((group, stream_id)).or_default(),
                    )?;
                    if let Some(complete) = finished {
                        handle_completed_sysex(
                            group,
                            ev.tick,
                            RawMidiKind::SysEx8,
                            complete,
                            &mut project,
                            &mut report,
                        )?;
                    }
                } else {
                    project.raw_midi_sidecar.push(RawMidiSidecar {
                        source_locator: format!("UMP.mt5.status({status:#x})@{}", ev.tick.0),
                        tick: ev.tick,
                        channel: None,
                        group: Some(group),
                        kind: RawMidiKind::UnmappedUmp(mt),
                        raw_bytes: words_to_be_bytes(&ev.words),
                    });
                }
            }
            other => {
                project.raw_midi_sidecar.push(RawMidiSidecar {
                    source_locator: format!("UMP.mt({other:#x})@{}", ev.tick.0),
                    tick: ev.tick,
                    channel: None,
                    group: Some(group),
                    kind: RawMidiKind::UnmappedUmp(other),
                    raw_bytes: words_to_be_bytes(&ev.words),
                });
                report.push(
                    LossSeverity::Info,
                    LossDomain::Metadata,
                    format!("UMP.mt({other:#x})@{}", ev.tick.0),
                    format!("unmapped UMP message type {other:#x} preserved in RawMidiSidecar"),
                    "RawMidiSidecar",
                );
            }
        }
    }

    // Close any dangling active UMP notes cleanly at max_tick
    for ((group, channel, key), mut queue) in active_notes {
        while let Some(mut active) = queue.pop_front() {
            let dur = max_tick.0.saturating_sub(active.note.start.0).max(1);
            active.note.length = Tick(dur);
            completed_notes
                .entry((group, channel))
                .or_default()
                .push(active.note);
            report.push(
                LossSeverity::Warning,
                LossDomain::Note,
                format!("UMP.g{group}.ch{channel}.k{key}@{}", max_tick.0),
                "unclosed UMP note at end of stream",
                "closed at stream end tick",
            );
        }
    }

    // Assemble TrackIrs across (group, channel)
    let mut keys: BTreeMap<(u8, u8), ()> = BTreeMap::new();
    for k in completed_notes.keys() {
        keys.insert(*k, ());
    }
    for (g, c, _) in lanes.keys() {
        keys.insert((*g, *c), ());
    }

    for (group, channel) in keys.keys().copied() {
        let mut notes = completed_notes
            .remove(&(group, channel))
            .unwrap_or_default();
        notes.sort_by_key(|n| (n.start, n.key));
        let track_lanes: Vec<AutomationLaneIr> = lanes
            .iter()
            .filter(|((g, c, _), _)| *g == group && *c == channel)
            .map(|(_, l)| l.clone())
            .collect();
        let trk_id = format!("ump_g{group}_ch{}", channel + 1);
        let clip_len = notes
            .iter()
            .map(|n| Tick(n.start.0.saturating_add(n.length.0)))
            .max()
            .unwrap_or(Tick(1))
            .max(Tick(1));
        let mut clips = Vec::new();
        if !notes.is_empty() {
            clips.push(ClipIr {
                id: format!("ump_clip_g{group}_ch{}", channel + 1),
                name: Some(format!("G{group}:Ch{}", channel + 1)),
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
            name: format!("Group {group} Ch {}", channel + 1),
            kind: TrackKind::Notes,
            parent_id: None,
            color: None,
            channel: ChannelIr {
                id: format!("ch_{trk_id}"),
                ..ChannelIr::default()
            },
            devices: Vec::new(),
            clips,
            automation_lanes: track_lanes,
        });
    }

    Ok((project, report))
}

fn push_note_expr_point(
    lanes: &mut Vec<NoteExpressionLane>,
    kind: NoteExpressionKind,
    offset: Tick,
    value_u32: u32,
    normalized: f64,
) {
    if let Some(existing) = lanes.iter_mut().find(|l| l.kind == kind) {
        existing.points.push(NoteExpressionPoint {
            offset,
            value_u32,
            normalized,
        });
    } else {
        lanes.push(NoteExpressionLane {
            kind,
            points: vec![NoteExpressionPoint {
                offset,
                value_u32,
                normalized,
            }],
        });
    }
}

fn reassemble_sysex(status: u8, slice: &[u8], buf: &mut Vec<u8>) -> Result<Option<Vec<u8>>> {
    match status {
        0x0 => {
            buf.clear();
            Ok(Some(slice.to_vec()))
        }
        0x1 => {
            buf.clear();
            buf.extend_from_slice(slice);
            Ok(None)
        }
        0x2 => {
            if buf.is_empty() {
                return Err(InterchangeError::UmpInvalid(
                    "SysEx continue packet without start packet".to_owned(),
                ));
            }
            buf.extend_from_slice(slice);
            Ok(None)
        }
        0x3 => {
            if buf.is_empty() {
                return Err(InterchangeError::UmpInvalid(
                    "SysEx end packet without start packet".to_owned(),
                ));
            }
            buf.extend_from_slice(slice);
            let done = std::mem::take(buf);
            Ok(Some(done))
        }
        other => Err(InterchangeError::UmpInvalid(format!(
            "invalid SysEx packet status {other:#x}"
        ))),
    }
}

fn handle_completed_sysex(
    group: u8,
    tick: Tick,
    kind: RawMidiKind,
    bytes: Vec<u8>,
    project: &mut InterchangeProject,
    report: &mut LossReport,
) -> Result<()> {
    // Check MIDI-CI Universal Non-RT SysEx: [0x7E, device_id, 0x0D, sub_id2 (0x30..=0x3F), ...]
    if bytes.len() >= 5 && bytes[0] == 0x7E && bytes[2] == 0x0D && (0x30..=0x3F).contains(&bytes[3])
    {
        if let Some(profile) = parse_midi_ci_property_exchange(group, &bytes)? {
            project.device_profiles.push(profile);
            report.push(
                LossSeverity::Info,
                LossDomain::Device,
                format!("UMP.MIDI-CI.g{group}@{}", tick.0),
                "MIDI-CI Property Exchange payload resolved into non-RT DeviceProfile",
                "DeviceProfile",
            );
            return Ok(());
        }
    }

    project.raw_midi_sidecar.push(RawMidiSidecar {
        source_locator: format!("UMP.SysEx.g{group}@{}", tick.0),
        tick,
        channel: None,
        group: Some(group),
        kind,
        raw_bytes: bytes,
    });
    report.push(
        LossSeverity::Info,
        LossDomain::Metadata,
        format!("UMP.SysEx.g{group}@{}", tick.0),
        "SysEx message preserved in RawMidiSidecar",
        "RawMidiSidecar",
    );
    Ok(())
}

fn parse_midi_ci_property_exchange(group: u8, bytes: &[u8]) -> Result<Option<DeviceProfile>> {
    // Standard MIDI-CI PE header:
    // [0]=0x7E, [1]=dev_id, [2]=0x0D, [3]=sub_id2, [4]=ci_version,
    // [5..9]=src_muid (4B), [9..13]=dst_muid (4B), [13]=req_id,
    // [14..16]=header_len (14-bit LSB/MSB or LE), [header], [num_chunks(2)], [chunk_num(2)], [data_len(2)], [data]
    let channel = if bytes[1] < 0x10 {
        Some(bytes[1])
    } else {
        None
    };
    let muid = if bytes.len() >= 9 {
        Some(u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]))
    } else {
        None
    };

    // Extract JSON objects from the frame cleanly:
    // 1. Try structured MIDI-CI PE offsets if length allows,
    // 2. Fallback to scanning top-level JSON `{...}` slices in the payload.
    let mut json_objects: Vec<serde_json::Value> = Vec::new();
    if bytes.len() >= 16 {
        let hdr_len = usize::from(bytes[14]) | (usize::from(bytes[15]) << 7);
        let hdr_start = 16;
        let hdr_end = hdr_start + hdr_len;
        if hdr_end <= bytes.len() && hdr_len > 0 {
            if let Ok(hdr_str) = std::str::from_utf8(&bytes[hdr_start..hdr_end]) {
                let val: serde_json::Value = serde_json::from_str(hdr_str).map_err(|e| {
                    InterchangeError::MidiCiJson(format!("invalid MIDI-CI header JSON: {e}"))
                })?;
                json_objects.push(val);
            }
            if hdr_end + 6 <= bytes.len() {
                let data_len =
                    usize::from(bytes[hdr_end + 4]) | (usize::from(bytes[hdr_end + 5]) << 7);
                let data_start = hdr_end + 6;
                let data_end = data_start + data_len;
                if data_end <= bytes.len() && data_len > 0 {
                    let data_str =
                        std::str::from_utf8(&bytes[data_start..data_end]).map_err(|_| {
                            InterchangeError::MidiCiJson("non-UTF-8 MIDI-CI body JSON".to_owned())
                        })?;
                    let val: serde_json::Value = serde_json::from_str(data_str).map_err(|e| {
                        InterchangeError::MidiCiJson(format!("invalid MIDI-CI body JSON: {e}"))
                    })?;
                    json_objects.push(val);
                }
            }
        }
    }

    if json_objects.is_empty() {
        if let Some(first_brace) = bytes.iter().position(|&b| b == b'{') {
            let candidate = std::str::from_utf8(&bytes[first_brace..])
                .map_err(|_| InterchangeError::MidiCiJson("non-UTF-8 MIDI-CI JSON".to_owned()))?;
            let val: serde_json::Value = serde_json::from_str(candidate)
                .map_err(|e| InterchangeError::MidiCiJson(format!("invalid MIDI-CI JSON: {e}")))?;
            json_objects.push(val);
        } else {
            return Ok(None);
        }
    }

    let mut resource = "DeviceInfo".to_owned();
    let mut name = None;
    let mut manufacturer = None;
    let mut version = None;
    let mut parameters = Vec::new();
    let mut presets = Vec::new();
    let mut combined = serde_json::Map::new();

    for obj in json_objects {
        if let Some(r) = obj.get("resource").and_then(|v| v.as_str()) {
            resource = r.to_owned();
        }
        if let Some(n) = obj
            .get("productName")
            .or_else(|| obj.get("name"))
            .and_then(|v| v.as_str())
        {
            name = Some(n.to_owned());
        }
        if let Some(m) = obj.get("manufacturer").and_then(|v| v.as_str()) {
            manufacturer = Some(m.to_owned());
        }
        if let Some(v) = obj.get("version").and_then(|v| v.as_str()) {
            version = Some(v.to_owned());
        }
        if let Some(arr) = obj.get("parameters").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(pname) = item.get("name").and_then(|v| v.as_str()) {
                    parameters.push(DeviceProfileParam {
                        name: pname.to_owned(),
                        path: item.get("path").and_then(|v| v.as_str()).map(str::to_owned),
                        default_value: item.get("default").and_then(|v| v.as_f64()),
                        min: item.get("min").and_then(|v| v.as_f64()),
                        max: item.get("max").and_then(|v| v.as_f64()),
                    });
                }
            }
        }
        if let Some(arr) = obj.get("presets").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(pname) = item.get("name").and_then(|v| v.as_str()) {
                    presets.push(DeviceProfilePreset {
                        name: pname.to_owned(),
                        bank: item.get("bank").and_then(|v| v.as_u64()).map(|v| v as u16),
                        program: item
                            .get("program")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as u8),
                    });
                }
            }
        }
        if let Some(map) = obj.as_object() {
            for (k, v) in map {
                combined.insert(k.clone(), v.clone());
            }
        }
    }

    Ok(Some(DeviceProfile {
        group,
        channel,
        muid,
        resource,
        name,
        manufacturer,
        version,
        raw_json: serde_json::Value::Object(combined),
        parameters,
        presets,
    }))
}

pub fn export_ump_midi2(project: &InterchangeProject) -> Result<(Vec<UmpEvent>, LossReport)> {
    let report = LossReport::new();
    let mut events = Vec::new();

    for trk in &project.tracks {
        for clip in &trk.clips {
            collect_clip_ump_midi2(clip, &mut events);
        }
        for lane in &trk.automation_lanes {
            collect_lane_ump_midi2(lane, &mut events);
        }
    }

    events.sort_by_key(|e| e.tick);
    Ok((events, report))
}

fn collect_clip_ump_midi2(clip: &ClipIr, events: &mut Vec<UmpEvent>) {
    match &clip.content {
        ClipContent::Notes { notes, automation } => {
            for n in notes {
                let g = u32::from(n.group & 0x0F);
                let ch = u32::from(n.channel & 0x0F);
                let key = u32::from(n.key & 0x7F);
                let (attr_type, attr_data) = if let Some(p) = n.pitch_7_9 {
                    (0x03u32, u32::from(p.0))
                } else {
                    (u32::from(n.attr_type), u32::from(n.attr_data))
                };
                let w0 = (0x4u32 << 28)
                    | (g << 24)
                    | (0x9u32 << 20)
                    | (ch << 16)
                    | (key << 8)
                    | attr_type;
                let w1 = (u32::from(n.velocity_u16) << 16) | attr_data;
                events.push(UmpEvent::new(n.start, vec![w0, w1]));

                for expr in &n.expression_lanes {
                    for pt in &expr.points {
                        let t = Tick(n.start.0.saturating_add(pt.offset.0));
                        let (status, idx) = match expr.kind {
                            NoteExpressionKind::RegisteredPerNoteController(i) => {
                                (0x0u32, u32::from(i))
                            }
                            NoteExpressionKind::AssignablePerNoteController(i) => {
                                (0x1u32, u32::from(i))
                            }
                            NoteExpressionKind::PerNotePitchBend => (0x6u32, 0u32),
                            NoteExpressionKind::PolyPressure => (0xAu32, 0u32),
                            NoteExpressionKind::Timbre => (0x0u32, 0x07u32),
                            NoteExpressionKind::Gain => (0x0u32, 0x01u32),
                            NoteExpressionKind::Pan => (0x0u32, 0x0Au32),
                        };
                        let ew0 = (0x4u32 << 28)
                            | (g << 24)
                            | (status << 20)
                            | (ch << 16)
                            | (key << 8)
                            | idx;
                        events.push(UmpEvent::new(t, vec![ew0, pt.value_u32]));
                    }
                }

                let off_tick = Tick(n.start.0.saturating_add(n.length.0));
                let ow0 = (0x4u32 << 28) | (g << 24) | (0x8u32 << 20) | (ch << 16) | (key << 8);
                let ow1 = u32::from(n.release_velocity_u16) << 16;
                events.push(UmpEvent::new(off_tick, vec![ow0, ow1]));
            }
            for lane in automation {
                collect_lane_ump_midi2(lane, events);
            }
        }
        ClipContent::Container(children) => {
            for child in children {
                collect_clip_ump_midi2(child, events);
            }
        }
        ClipContent::Audio(_) | ClipContent::Empty => {}
    }
}

fn collect_lane_ump_midi2(lane: &AutomationLaneIr, events: &mut Vec<UmpEvent>) {
    let g = u32::from(lane.target.group.unwrap_or(0) & 0x0F);
    let ch = u32::from(lane.target.channel.unwrap_or(0) & 0x0F);
    for pt in &lane.points {
        let raw = pt.raw_u32.unwrap_or_else(|| {
            if matches!(lane.target.kind, AutomationTargetKind::ChannelPitchBend) {
                ((pt.value.clamp(-1.0, 1.0) + 1.0) * 0.5 * f64::from(u32::MAX)).round() as u32
            } else {
                (pt.value.clamp(0.0, 1.0) * f64::from(u32::MAX)).round() as u32
            }
        });
        match lane.target.kind {
            AutomationTargetKind::ControlChange => {
                let cc = u32::from(lane.target.cc.unwrap_or(1) & 0x7F);
                let w0 = (0x4u32 << 28) | (g << 24) | (0xBu32 << 20) | (ch << 16) | (cc << 8);
                events.push(UmpEvent::new(pt.time, vec![w0, raw]));
            }
            AutomationTargetKind::ChannelPitchBend => {
                let w0 = (0x4u32 << 28) | (g << 24) | (0xEu32 << 20) | (ch << 16);
                events.push(UmpEvent::new(pt.time, vec![w0, raw]));
            }
            AutomationTargetKind::ChannelPressure => {
                let w0 = (0x4u32 << 28) | (g << 24) | (0xDu32 << 20) | (ch << 16);
                events.push(UmpEvent::new(pt.time, vec![w0, raw]));
            }
            AutomationTargetKind::Rpn => {
                let val = lane.target.rpn.unwrap_or(0);
                let bank = u32::from((val >> 7) & 0x7F);
                let idx = u32::from(val & 0x7F);
                let w0 =
                    (0x4u32 << 28) | (g << 24) | (0x2u32 << 20) | (ch << 16) | (bank << 8) | idx;
                events.push(UmpEvent::new(pt.time, vec![w0, raw]));
            }
            AutomationTargetKind::Nrpn => {
                let val = lane.target.nrpn.unwrap_or(0);
                let bank = u32::from((val >> 7) & 0x7F);
                let idx = u32::from(val & 0x7F);
                let w0 =
                    (0x4u32 << 28) | (g << 24) | (0x3u32 << 20) | (ch << 16) | (bank << 8) | idx;
                events.push(UmpEvent::new(pt.time, vec![w0, raw]));
            }
            AutomationTargetKind::ProgramChange => {
                let prog = (pt.value.round() as u32) & 0x7F;
                let w0 = (0x4u32 << 28) | (g << 24) | (0xCu32 << 20) | (ch << 16);
                events.push(UmpEvent::new(pt.time, vec![w0, prog << 24]));
            }
            _ => {}
        }
    }
}

pub fn export_ump_midi1(project: &InterchangeProject) -> Result<(Vec<UmpEvent>, LossReport)> {
    let mut report = LossReport::new();
    let mut events = Vec::new();
    let mut vel_quant_count = 0usize;
    let mut cc_quant_count = 0usize;
    let mut dropped_pitch_7_9 = 0usize;
    let mut dropped_expr_lanes = 0usize;
    let mut multi_group_collisions = 0usize;

    for trk in &project.tracks {
        for clip in &trk.clips {
            collect_clip_ump_midi1(
                clip,
                &mut events,
                &mut vel_quant_count,
                &mut dropped_pitch_7_9,
                &mut dropped_expr_lanes,
                &mut multi_group_collisions,
            );
        }
        for lane in &trk.automation_lanes {
            collect_lane_ump_midi1(lane, &mut events, &mut cc_quant_count);
        }
    }

    if vel_quant_count > 0 {
        report.push(
            LossSeverity::Approximated,
            LossDomain::Note,
            "ump.export_midi1",
            format!("{vel_quant_count} note velocity value(s) quantized from 16-bit to 7-bit"),
            "M2-104-UM 16->7 bit velocity down-conversion",
        );
    }
    if cc_quant_count > 0 {
        report.push(
            LossSeverity::Approximated,
            LossDomain::Automation,
            "ump.export_midi1",
            format!("{cc_quant_count} controller/bend sample(s) quantized from 32-bit to 7/14-bit"),
            "M2-104-UM 32->7/14 bit down-conversion",
        );
    }
    if dropped_pitch_7_9 > 0 {
        report.push(
            LossSeverity::Dropped,
            LossDomain::Note,
            "ump.export_midi1",
            format!(
                "{dropped_pitch_7_9} Pitch 7.9 microtuning note attribute(s) dropped in MIDI 1.0"
            ),
            "emitted standard 7-bit note key",
        );
    }
    if dropped_expr_lanes > 0 {
        report.push(
            LossSeverity::Dropped,
            LossDomain::Expression,
            "ump.export_midi1",
            format!("{dropped_expr_lanes} per-note expression lane(s) (per-note bend/controllers) dropped in MIDI 1.0"),
            "omitted per-note expression",
        );
    }
    if multi_group_collisions > 0 {
        report.push(
            LossSeverity::Dropped,
            LossDomain::Routing,
            "ump.export_midi1",
            format!("{multi_group_collisions} note(s) on UMP Group > 0 collapsed onto single 16-channel MIDI 1.0 bus"),
            "remapped Group > 0 onto Group 0",
        );
    }

    events.sort_by_key(|e| e.tick);
    Ok((events, report))
}

fn collect_clip_ump_midi1(
    clip: &ClipIr,
    events: &mut Vec<UmpEvent>,
    vel_quant_count: &mut usize,
    dropped_pitch_7_9: &mut usize,
    dropped_expr_lanes: &mut usize,
    multi_group_collisions: &mut usize,
) {
    match &clip.content {
        ClipContent::Notes { notes, automation } => {
            for n in notes {
                if n.group > 0 {
                    *multi_group_collisions += 1;
                }
                if n.pitch_7_9.is_some() {
                    *dropped_pitch_7_9 += 1;
                }
                if !n.expression_lanes.is_empty() {
                    *dropped_expr_lanes += n.expression_lanes.len();
                }
                let v7 = scale_16_to_7_velocity(n.velocity_u16);
                let rel7 = scale_16_to_7_release(n.release_velocity_u16);
                if scale_7_to_16(v7) != n.velocity_u16 {
                    *vel_quant_count += 1;
                }
                let ch = u32::from(n.channel & 0x0F);
                let key = u32::from(n.key & 0x7F);
                let w_on =
                    (0x2u32 << 28) | (0x9u32 << 20) | (ch << 16) | (key << 8) | u32::from(v7);
                events.push(UmpEvent::new(n.start, vec![w_on]));

                let off_tick = Tick(n.start.0.saturating_add(n.length.0));
                let w_off =
                    (0x2u32 << 28) | (0x8u32 << 20) | (ch << 16) | (key << 8) | u32::from(rel7);
                events.push(UmpEvent::new(off_tick, vec![w_off]));
            }
            for lane in automation {
                collect_lane_ump_midi1(lane, events, &mut 0);
            }
        }
        ClipContent::Container(children) => {
            for child in children {
                collect_clip_ump_midi1(
                    child,
                    events,
                    vel_quant_count,
                    dropped_pitch_7_9,
                    dropped_expr_lanes,
                    multi_group_collisions,
                );
            }
        }
        ClipContent::Audio(_) | ClipContent::Empty => {}
    }
}

fn collect_lane_ump_midi1(
    lane: &AutomationLaneIr,
    events: &mut Vec<UmpEvent>,
    cc_quant_count: &mut usize,
) {
    let ch = u32::from(lane.target.channel.unwrap_or(0) & 0x0F);
    for pt in &lane.points {
        match lane.target.kind {
            AutomationTargetKind::ControlChange => {
                let cc = u32::from(lane.target.cc.unwrap_or(1) & 0x7F);
                let v7 = pt
                    .raw_u32
                    .map(scale_32_to_7)
                    .unwrap_or_else(|| (pt.value.clamp(0.0, 1.0) * 127.0).round() as u8);
                if let Some(raw) = pt.raw_u32 {
                    if scale_7_to_32(v7) != raw {
                        *cc_quant_count += 1;
                    }
                }
                let w0 =
                    (0x2u32 << 28) | (0xBu32 << 20) | (ch << 16) | (cc << 8) | u32::from(v7 & 0x7F);
                events.push(UmpEvent::new(pt.time, vec![w0]));
            }
            AutomationTargetKind::ChannelPitchBend => {
                let v14 = pt.raw_u32.map(scale_32_to_14).unwrap_or_else(|| {
                    ((pt.value.clamp(-1.0, 1.0) * 8191.0) + 8192.0).round() as u16
                });
                if let Some(raw) = pt.raw_u32 {
                    if scale_14_to_32(v14) != raw {
                        *cc_quant_count += 1;
                    }
                }
                let lsb = u32::from((v14 & 0x7F) as u8);
                let msb = u32::from(((v14 >> 7) & 0x7F) as u8);
                let w0 = (0x2u32 << 28) | (0xEu32 << 20) | (ch << 16) | (lsb << 8) | msb;
                events.push(UmpEvent::new(pt.time, vec![w0]));
            }
            AutomationTargetKind::ChannelPressure => {
                let v7 = pt
                    .raw_u32
                    .map(scale_32_to_7)
                    .unwrap_or_else(|| (pt.value.clamp(0.0, 1.0) * 127.0).round() as u8);
                if let Some(raw) = pt.raw_u32 {
                    if scale_7_to_32(v7) != raw {
                        *cc_quant_count += 1;
                    }
                }
                let w0 = (0x2u32 << 28) | (0xDu32 << 20) | (ch << 16) | (u32::from(v7 & 0x7F) << 8);
                events.push(UmpEvent::new(pt.time, vec![w0]));
            }
            _ => {}
        }
    }
}

fn words_to_be_bytes(words: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 4);
    for w in words {
        out.extend_from_slice(&w.to_be_bytes());
    }
    out
}
