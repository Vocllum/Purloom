use purloom_app::studio::{ProposalDiffSummary, ProposalId, ProposalStageSession};
use purloom_core::{
    ClipId, ClipMixProps, Command, DeviceId, LoopRange, NewNote, ParamKey, Tempo, TempoMap, Tick,
    TrackId, TrackMix,
};
use serde_json::{json, Value};

use crate::evidence::Error;

const INVALID_ARGUMENTS: Error = Error(
    "INVALID_ARGUMENTS",
    "Arguments do not match the tool schema",
);

pub(crate) fn parse_commands(value: &Value) -> Result<Vec<Command>, Error> {
    let items = value.as_array().ok_or(INVALID_ARGUMENTS)?;
    if items.is_empty() || items.len() > 256 {
        return Err(INVALID_ARGUMENTS);
    }
    items.iter().map(parse_command).collect()
}

fn parse_command(value: &Value) -> Result<Command, Error> {
    let obj = value.as_object().ok_or(INVALID_ARGUMENTS)?;
    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or(INVALID_ARGUMENTS)?;
    match kind {
        "add_track" => {
            reject_unknown(obj, &["kind", "name"])?;
            let name = req_nonempty_str(obj, "name")?;
            Ok(Command::AddTrack { name })
        }
        "rename_track" => {
            reject_unknown(obj, &["kind", "track_id", "name"])?;
            let id = TrackId(req_u64(obj, "track_id")?);
            let name = req_nonempty_str(obj, "name")?;
            Ok(Command::RenameTrack { id, name })
        }
        "set_track_mix" => {
            reject_unknown(obj, &["kind", "track_id", "gain", "pan", "mute", "solo"])?;
            let id = TrackId(req_u64(obj, "track_id")?);
            let gain = opt_f32(obj, "gain", 1.0)?;
            let pan = opt_f32(obj, "pan", 0.0)?;
            let mute = opt_bool(obj, "mute", false)?;
            let solo = opt_bool(obj, "solo", false)?;
            Ok(Command::SetTrackMix {
                id,
                mix: TrackMix {
                    gain,
                    pan,
                    mute,
                    solo,
                },
            })
        }
        "add_note_clip" => {
            reject_unknown(obj, &["kind", "track_id", "start", "length"])?;
            let track = TrackId(req_u64(obj, "track_id")?);
            let start = Tick(req_i64(obj, "start")?);
            let length = Tick(req_i64(obj, "length")?);
            Ok(Command::AddNoteClip {
                track,
                start,
                length,
            })
        }
        "move_note_clip" => {
            reject_unknown(obj, &["kind", "clip_id", "start"])?;
            let id = ClipId(req_u64(obj, "clip_id")?);
            let start = Tick(req_i64(obj, "start")?);
            Ok(Command::MoveNoteClip { id, start })
        }
        "resize_note_clip" => {
            reject_unknown(obj, &["kind", "clip_id", "length"])?;
            let id = ClipId(req_u64(obj, "clip_id")?);
            let length = Tick(req_i64(obj, "length")?);
            Ok(Command::ResizeNoteClip { id, length })
        }
        "add_notes" => {
            reject_unknown(obj, &["kind", "clip_id", "notes"])?;
            let clip = ClipId(req_u64(obj, "clip_id")?);
            let notes = parse_notes(obj.get("notes").ok_or(INVALID_ARGUMENTS)?)?;
            Ok(Command::AddNotes { clip, notes })
        }
        "set_notes" => {
            reject_unknown(obj, &["kind", "clip_id", "notes"])?;
            let clip = ClipId(req_u64(obj, "clip_id")?);
            let notes = parse_notes(obj.get("notes").ok_or(INVALID_ARGUMENTS)?)?;
            Ok(Command::SetNotes { clip, notes })
        }
        "set_device_enabled" => {
            reject_unknown(obj, &["kind", "device_id", "enabled"])?;
            let id = DeviceId(req_u64(obj, "device_id")?);
            let enabled = obj
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or(INVALID_ARGUMENTS)?;
            Ok(Command::SetDeviceEnabled { id, enabled })
        }
        "set_device_param" => {
            reject_unknown(obj, &["kind", "device_id", "key", "value"])?;
            let id = DeviceId(req_u64(obj, "device_id")?);
            let key_str = req_nonempty_str(obj, "key")?;
            let key = ParamKey::new(&key_str).map_err(|_| INVALID_ARGUMENTS)?;
            let value = req_f64(obj, "value")?;
            Ok(Command::SetDeviceParam { id, key, value })
        }
        "set_loop_range" => {
            reject_unknown(obj, &["kind", "start", "end"])?;
            let start = obj.get("start").and_then(|v| (!v.is_null()).then_some(v));
            let end = obj.get("end").and_then(|v| (!v.is_null()).then_some(v));
            let range = match (start, end) {
                (None, None) => None,
                (Some(s), Some(e)) => {
                    let start = Tick(s.as_i64().ok_or(INVALID_ARGUMENTS)?);
                    let end = Tick(e.as_i64().ok_or(INVALID_ARGUMENTS)?);
                    Some(LoopRange { start, end })
                }
                _ => return Err(INVALID_ARGUMENTS),
            };
            Ok(Command::SetLoopRange(range))
        }
        "set_clip_mix_props" => {
            reject_unknown(
                obj,
                &[
                    "kind",
                    "clip_id",
                    "fade_in_ticks",
                    "fade_out_ticks",
                    "fade_in_curve",
                    "fade_out_curve",
                    "gain_db",
                    "loop_enabled",
                    "loop_length_ticks",
                    "reverse",
                    "pitch_semitones",
                ],
            )?;
            let clip = ClipId(req_u64(obj, "clip_id")?);
            let mut props = ClipMixProps::default();
            if let Some(v) = obj.get("fade_in_ticks") {
                props.fade_in_ticks = Tick(v.as_i64().ok_or(INVALID_ARGUMENTS)?);
            }
            if let Some(v) = obj.get("fade_out_ticks") {
                props.fade_out_ticks = Tick(v.as_i64().ok_or(INVALID_ARGUMENTS)?);
            }
            props.fade_in_curve = opt_f32(obj, "fade_in_curve", props.fade_in_curve)?;
            props.fade_out_curve = opt_f32(obj, "fade_out_curve", props.fade_out_curve)?;
            props.gain_db = opt_f32(obj, "gain_db", props.gain_db)?;
            props.loop_enabled = opt_bool(obj, "loop_enabled", props.loop_enabled)?;
            if let Some(v) = obj.get("loop_length_ticks") {
                props.loop_length_ticks = if v.is_null() {
                    None
                } else {
                    Some(Tick(v.as_i64().ok_or(INVALID_ARGUMENTS)?))
                };
            }
            props.reverse = opt_bool(obj, "reverse", props.reverse)?;
            props.pitch_semitones = opt_f32(obj, "pitch_semitones", props.pitch_semitones)?;
            Ok(Command::SetClipMixProps {
                clip,
                props: Some(props),
            })
        }
        "set_tempo_bpm" => {
            reject_unknown(obj, &["kind", "bpm"])?;
            let bpm = req_f64(obj, "bpm")?;
            if bpm <= 0.0 || bpm > 10_000.0 {
                return Err(INVALID_ARGUMENTS);
            }
            let milli = (bpm * 1000.0).round() as u32;
            let tempo = Tempo::from_milli_bpm(milli).map_err(|_| INVALID_ARGUMENTS)?;
            Ok(Command::SetTempoMap {
                tempo_map: TempoMap::constant(tempo),
            })
        }
        _ => Err(INVALID_ARGUMENTS),
    }
}

fn parse_notes(value: &Value) -> Result<Vec<NewNote>, Error> {
    let items = value.as_array().ok_or(INVALID_ARGUMENTS)?;
    if items.is_empty() {
        return Err(INVALID_ARGUMENTS);
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let obj = item.as_object().ok_or(INVALID_ARGUMENTS)?;
        reject_unknown(obj, &["start", "length", "key", "velocity"])?;
        let start = Tick(req_i64(obj, "start")?);
        let length = Tick(req_i64(obj, "length")?);
        let key_u64 = req_u64(obj, "key")?;
        let vel_u64 = req_u64(obj, "velocity")?;
        let key = u8::try_from(key_u64).map_err(|_| INVALID_ARGUMENTS)?;
        let velocity = u8::try_from(vel_u64).map_err(|_| INVALID_ARGUMENTS)?;
        out.push(NewNote {
            start,
            length,
            key,
            velocity,
        });
    }
    Ok(out)
}

fn reject_unknown(obj: &serde_json::Map<String, Value>, allowed: &[&str]) -> Result<(), Error> {
    if obj.keys().any(|key| !allowed.contains(&key.as_str())) {
        Err(INVALID_ARGUMENTS)
    } else {
        Ok(())
    }
}

fn req_nonempty_str(obj: &serde_json::Map<String, Value>, field: &str) -> Result<String, Error> {
    obj.get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or(INVALID_ARGUMENTS)
}

fn req_u64(obj: &serde_json::Map<String, Value>, field: &str) -> Result<u64, Error> {
    obj.get(field)
        .and_then(Value::as_u64)
        .ok_or(INVALID_ARGUMENTS)
}

fn req_i64(obj: &serde_json::Map<String, Value>, field: &str) -> Result<i64, Error> {
    obj.get(field)
        .and_then(Value::as_i64)
        .ok_or(INVALID_ARGUMENTS)
}

fn req_f64(obj: &serde_json::Map<String, Value>, field: &str) -> Result<f64, Error> {
    obj.get(field)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or(INVALID_ARGUMENTS)
}

fn opt_f32(obj: &serde_json::Map<String, Value>, field: &str, default: f32) -> Result<f32, Error> {
    match obj.get(field) {
        None => Ok(default),
        Some(value) => {
            let v = value
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or(INVALID_ARGUMENTS)? as f32;
            if v.is_finite() {
                Ok(v)
            } else {
                Err(INVALID_ARGUMENTS)
            }
        }
    }
}

fn opt_bool(
    obj: &serde_json::Map<String, Value>,
    field: &str,
    default: bool,
) -> Result<bool, Error> {
    match obj.get(field) {
        None => Ok(default),
        Some(value) => value.as_bool().ok_or(INVALID_ARGUMENTS),
    }
}

pub(crate) fn diff_to_json(diff: &ProposalDiffSummary, current_revision: u64) -> Value {
    json!({
        "label": diff.label,
        "base_revision": diff.base_revision,
        "stale": diff.is_stale(current_revision),
        "command_count": diff.command_count,
        "tracks_touched": diff.tracks_touched.iter().map(|id| id.0).collect::<Vec<_>>(),
        "clips_touched": diff.clips_touched.iter().map(|id| id.0).collect::<Vec<_>>(),
        "notes_added": diff.notes_added,
        "notes_removed": diff.notes_removed,
        "notes_modified": diff.notes_modified,
        "devices_touched": diff.devices_touched.iter().map(|id| id.0).collect::<Vec<_>>(),
        "has_changes": diff.has_changes,
    })
}

pub(crate) fn proposal_summary_json(
    id: ProposalId,
    session: &ProposalStageSession,
    current_revision: u64,
) -> Value {
    json!({
        "proposal_id": id,
        "label": session.label(),
        "base_revision": session.base_revision(),
        "current_revision": current_revision,
        "stale": session.is_stale(current_revision),
        "diff": diff_to_json(session.diff_summary(), current_revision),
    })
}
