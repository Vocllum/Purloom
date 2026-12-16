use crate::{ClipId, DeviceId, Panel, PanelId, Project, Track, TrackId, SUITE_KIND};
use serde_json::{json, Value};

const V1: (&str, u32) = ("purloom.track_freeze_snapshot", 1);
const WITH_MUTE: (&str, u32) = ("purloom.track_freeze_snapshot.v2", 2);
const SOURCE: &str = "printed_edge_source";

impl Panel {
    pub const FREEZE_SNAPSHOT_NAME: &'static str = V1.0;

    pub fn is_freeze_snapshot(&self) -> bool {
        matches!((self.name.as_str(), self.schema), V1 | WITH_MUTE)
    }

    pub fn freeze_snapshot(
        record: impl serde::Serialize,
        includes_muted: bool,
        track: TrackId,
        snapshot: DeviceId,
        content_hash: &str,
    ) -> serde_json::Result<Self> {
        let (name, schema) = if includes_muted { WITH_MUTE } else { V1 };
        let Value::Object(mut fields) = serde_json::to_value(record)? else {
            return Err(serde::ser::Error::custom(
                "expected a freeze snapshot object",
            ));
        };
        fields.insert(
            SOURCE.to_owned(),
            json!({
                "v": 1,
                "track": track.0,
                "snapshot": snapshot.0,
                "content_hash": content_hash
            }),
        );
        Ok(Self {
            id: PanelId(1),
            name: name.to_owned(),
            schema,
            bindings: Vec::new(),
            blob: Value::Object(fields),
        })
    }
}

fn check_origins(blob: &Value) -> Option<()> {
    let audio = blob.get("original_audio_clips")?.as_array()?;
    let midi = blob.get("original_note_clips")?.as_array()?;
    if audio.is_empty() && midi.is_empty() {
        return None;
    }
    for clip in audio.iter().chain(midi) {
        clip.get("original_clip_id")?.as_u64()?;
        clip.get("start")?.as_i64()?;
    }
    for clip in audio {
        clip.get("asset")?.as_u64()?;
        if clip.get("source_offset")?.as_i64()? < 0 || clip.get("source_frames")?.as_i64()? <= 0 {
            return None;
        }
    }
    for clip in midi {
        if clip.get("length")?.as_i64()? <= 0 {
            return None;
        }
        clip.get("notes")?.as_array()?;
    }
    for state in blob.get("device_states")?.as_array()? {
        state.get("device_id")?.as_u64()?;
        state.get("was_enabled")?.as_bool()?;
    }
    Some(())
}

impl Track {
    fn print_metadata(&self) -> Option<(&Value, &str)> {
        let mut snapshots = self.devices.iter().filter(|device| {
            device.kind.as_str() == SUITE_KIND
                && device
                    .inner
                    .as_deref()
                    .is_some_and(|s| s.panels.iter().any(Panel::is_freeze_snapshot))
        });
        let snapshot = snapshots.next()?;
        if snapshots.next().is_some()
            || snapshot.module_version != 1
            || snapshot.enabled
            || !snapshot.params.is_empty()
            || !snapshot.assets.is_empty()
        {
            return None;
        }
        let suite = snapshot.inner.as_deref()?;
        let [panel] = suite.panels.as_slice() else {
            return None;
        };
        if panel.id.0 != snapshot.id.0.checked_add(1)?
            || !panel.bindings.is_empty()
            || !suite.nodes.is_empty()
            || !suite.wires.is_empty()
            || !suite.ports.is_empty()
            || !suite.exposed.is_empty()
            || !suite.presets.is_empty()
            || suite.origin.is_some()
        {
            return None;
        }
        let blob = &panel.blob;
        let source = blob.get(SOURCE)?;
        if source.get("v")?.as_u64()? != 1
            || source.get("track")?.as_u64()? != self.id.0
            || source.get("snapshot")?.as_u64()? != snapshot.id.0
            || blob.get("frozen_clip_id")?.as_u64()?.checked_add(1)? != snapshot.id.0
        {
            return None;
        }
        check_origins(blob)?;
        Some((blob, source.get("content_hash")?.as_str()?))
    }

    /// Returns only the untouched, whole print whose edge treatment was recorded at freeze time.
    pub fn intact_freeze_print(&self, project: &Project) -> Option<ClipId> {
        let (blob, content_hash) = self.print_metadata()?;
        let id = ClipId(blob.get("frozen_clip_id")?.as_u64()?);
        let clip = project.clips().get(&id)?;
        let asset = project.assets().get(&clip.asset)?;
        if clip.track != self.id
            || clip.asset.0 != blob.get("frozen_asset_id")?.as_u64()?
            || clip.asset.0.checked_add(1)? != id.0
            || clip.start.0 != blob.get("start_tick")?.as_i64()?
            || clip.source_offset != 0
            || clip.source_frames != asset.frames
            || clip.stretch_length.is_some()
            || project.clip_warp_spec(id).is_some()
            || project.clip_links().contains_key(&id)
            || project.container_of_clip(id).is_some()
            || project
                .clip_mix_props(id)
                .is_some_and(|props| !props.is_default())
            || asset.channels != 2
            || content_hash != asset.content_hash
            || asset.rel_path != blob.get("rel_path")?.as_str()?
            || asset.frames != blob.get("frames")?.as_i64()?
            || u64::from(asset.sample_rate) != blob.get("sample_rate")?.as_u64()?
            || blob.get("content_end_tick")?.as_i64()? <= clip.start.0
            || blob.get("tail_ticks")?.as_i64()? < 0
        {
            return None;
        }
        Some(id)
    }
}
