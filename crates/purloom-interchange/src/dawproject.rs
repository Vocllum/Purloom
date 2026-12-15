use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{InterchangeError, Result};
use crate::ir::{
    ApplicationInfo, AssetIr, AudioClipIr, AutomationCurveShape, AutomationLaneIr,
    AutomationPointIr, AutomationTargetIr, AutomationTargetKind, BuiltinDeviceIr, ChannelIr,
    ClipContent, ClipIr, ClipLinkId, DeviceIr, InterchangeProject, KeySigPoint, LauncherSlotIr,
    LoopRange, MarkerIr, Meter, MilliBpm, MissingPluginPlaceholder, NoteExpressionKind,
    NoteExpressionLane, NoteExpressionPoint, NoteIr, PluginFormat, PluginParamBinding,
    ProjectMetadata, SceneIr, SendIr, SendTap, TempoPoint, Tick, TimeSigPoint, TimeUnit, TrackIr,
    TrackKind, TransportIr, WarpMarkerIr,
};
use crate::loss::{LossDomain, LossReport, LossSeverity};
use crate::xml::{parse_xml, write_xml_document, XmlElement};
use crate::zip_container::{read_zip_entries, write_zip_entries, ZipLimits, ZipMethod};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginAvailability {
    Available,
    Unavailable,
}

pub trait PluginResolver {
    fn resolve(&self, format: &PluginFormat, plugin_id: &str) -> PluginAvailability;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AllPluginsUnavailable;

impl PluginResolver for AllPluginsUnavailable {
    fn resolve(&self, _format: &PluginFormat, _plugin_id: &str) -> PluginAvailability {
        PluginAvailability::Unavailable
    }
}

#[derive(Debug, Clone, Default)]
pub struct AllowListPluginResolver {
    available_ids: HashSet<String>,
}

impl AllowListPluginResolver {
    pub fn with_ids<I: IntoIterator<Item = String>>(ids: I) -> Self {
        Self {
            available_ids: ids.into_iter().collect(),
        }
    }
}

impl PluginResolver for AllowListPluginResolver {
    fn resolve(&self, _format: &PluginFormat, plugin_id: &str) -> PluginAvailability {
        if self.available_ids.contains(plugin_id) {
            PluginAvailability::Available
        } else {
            PluginAvailability::Unavailable
        }
    }
}

pub fn validate_dawproject_structure(
    project_root: &XmlElement,
    metadata_root: Option<&XmlElement>,
) -> Result<()> {
    if project_root.name != "Project" {
        return Err(InterchangeError::SchemaValidation(format!(
            "project.xml root element must be <Project>, got <{}>",
            project_root.name
        )));
    }
    if project_root
        .attr("version")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        return Err(InterchangeError::SchemaValidation(
            "<Project> missing required 'version' attribute".to_owned(),
        ));
    }

    for child in &project_root.children {
        match child.name.as_str() {
            "Application" | "Transport" | "Structure" | "Arrangement" | "Scenes" | "MetaData" => {}
            other => {
                return Err(InterchangeError::SchemaValidation(format!(
                    "unexpected top-level element <{other}> under <Project>"
                )));
            }
        }
    }

    if let Some(structure) = project_root.child("Structure") {
        validate_structure_tracks(structure)?;
    }

    if let Some(meta) = metadata_root {
        if meta.name != "MetaData" {
            return Err(InterchangeError::SchemaValidation(format!(
                "metadata.xml root element must be <MetaData>, got <{}>",
                meta.name
            )));
        }
    }

    Ok(())
}

fn validate_structure_tracks(parent: &XmlElement) -> Result<()> {
    for child in &parent.children {
        if child.name == "Track" {
            if child
                .attr("id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                return Err(InterchangeError::SchemaValidation(
                    "<Track> missing required 'id' attribute".to_owned(),
                ));
            }
            validate_structure_tracks(child)?;
        }
    }
    Ok(())
}

pub fn import_dawproject_bytes(bytes: &[u8]) -> Result<(InterchangeProject, LossReport)> {
    import_dawproject_bytes_with_resolver(bytes, &AllPluginsUnavailable)
}

pub fn import_dawproject_file(path: &Path) -> Result<(InterchangeProject, LossReport)> {
    import_dawproject_file_with_resolver(path, &AllPluginsUnavailable)
}

pub fn import_dawproject_file_with_resolver(
    path: &Path,
    resolver: &dyn PluginResolver,
) -> Result<(InterchangeProject, LossReport)> {
    let bytes = fs::read(path)?;
    import_dawproject_bytes_with_resolver(&bytes, resolver)
}

pub fn import_dawproject_bytes_with_resolver(
    bytes: &[u8],
    resolver: &dyn PluginResolver,
) -> Result<(InterchangeProject, LossReport)> {
    let mut report = LossReport::new();

    let entries = read_zip_entries(bytes, &ZipLimits::default())?;
    let project_xml_bytes = entries.get("project.xml").ok_or_else(|| {
        InterchangeError::SchemaValidation("DAWproject archive missing project.xml".to_owned())
    })?;
    let project_xml_str = std::str::from_utf8(project_xml_bytes)
        .map_err(|_| InterchangeError::XmlMalformed("project.xml is not valid UTF-8".to_owned()))?;
    let project_root = parse_xml(project_xml_str)?;

    let metadata_root = if let Some(meta_bytes) = entries.get("metadata.xml") {
        let meta_str = std::str::from_utf8(meta_bytes).map_err(|_| {
            InterchangeError::XmlMalformed("metadata.xml is not valid UTF-8".to_owned())
        })?;
        Some(parse_xml(meta_str)?)
    } else {
        report.push(
            LossSeverity::Info,
            LossDomain::Metadata,
            "metadata.xml",
            "metadata.xml absent from DAWproject archive",
            "initialized default ProjectMetadata",
        );
        None
    };

    validate_dawproject_structure(&project_root, metadata_root.as_ref())?;

    let mut id_table = HashSet::new();
    collect_unique_ids(&project_root, &mut id_table)?;

    let mut project = InterchangeProject {
        schema_version: project_root.attr("version").unwrap_or("1.0").to_owned(),
        ..InterchangeProject::default()
    };

    if let Some(app_el) = project_root.child("Application") {
        project.application = ApplicationInfo {
            name: app_el.attr("name").unwrap_or("Unknown").to_owned(),
            version: app_el.attr("version").unwrap_or("0.0").to_owned(),
        };
    }

    if let Some(meta_el) = metadata_root
        .as_ref()
        .or_else(|| project_root.child("MetaData"))
    {
        parse_metadata(meta_el, &mut project.metadata);
    }

    if let Some(transport_el) = project_root.child("Transport") {
        parse_transport(transport_el, &mut project.transport, &mut report);
    }

    let mut track_index_by_id: HashMap<String, usize> = HashMap::new();
    let mut channel_to_track: HashMap<String, usize> = HashMap::new();
    let mut deferred_channel_dests: Vec<(usize, String)> = Vec::new();
    let mut deferred_sends: Vec<(usize, String, SendIr)> = Vec::new();

    if let Some(structure_el) = project_root.child("Structure") {
        parse_tracks_recursive(
            structure_el,
            None,
            &entries,
            resolver,
            &mut project.tracks,
            &mut track_index_by_id,
            &mut channel_to_track,
            &mut deferred_channel_dests,
            &mut deferred_sends,
            &mut report,
        );
    }

    let mut scene_id_set = HashSet::new();
    if let Some(scenes_el) = project_root.child("Scenes") {
        for (idx, scene_el) in scenes_el.children_named("Scene").enumerate() {
            let sid = scene_el
                .attr("id")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("scene_{}", idx + 1));
            scene_id_set.insert(sid.clone());
            project.scenes.push(SceneIr {
                id: sid,
                name: scene_el
                    .attr("name")
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Scene {}", idx + 1)),
                index: idx as u32,
            });
        }
    }

    for (trk_idx, dest_id) in deferred_channel_dests {
        if id_table.contains(&dest_id) {
            project.tracks[trk_idx].channel.destination_id = Some(dest_id);
        } else {
            report.push(
                LossSeverity::Warning,
                LossDomain::Routing,
                format!(
                    "Track[{}].Channel.destination={dest_id}",
                    project.tracks[trk_idx].id
                ),
                format!("unresolved Channel destination IDREF '{dest_id}'"),
                "cleared unresolved destination",
            );
        }
    }

    for (trk_idx, src_loc, send) in deferred_sends {
        if id_table.contains(&send.destination_id) {
            project.tracks[trk_idx].channel.sends.push(send);
        } else {
            report.push(
                LossSeverity::Warning,
                LossDomain::Routing,
                src_loc,
                format!(
                    "unresolved Send destination IDREF '{}'",
                    send.destination_id
                ),
                "dropped unresolved send route",
            );
        }
    }

    let mut asset_by_path: HashMap<String, String> = HashMap::new();
    let mut assets: Vec<AssetIr> = Vec::new();
    let mut clip_ids = ClipImportIds {
        xml_ids: &id_table,
        next_generated: 1,
        audio_timeline_owner: HashMap::new(),
    };

    if let Some(arr_el) = project_root.child("Arrangement") {
        parse_arrangement(
            arr_el,
            &entries,
            &track_index_by_id,
            &mut project.tracks,
            &mut asset_by_path,
            &mut assets,
            &mut clip_ids,
            &mut report,
        )?;
    }

    if let Some(scenes_el) = project_root.child("Scenes") {
        for scene_el in scenes_el.children_named("Scene") {
            let scene_id = scene_el.attr("id").unwrap_or_default().to_owned();
            for slot_el in scene_el.children_named("ClipSlot") {
                let track_ref = slot_el.attr("track").unwrap_or_default();
                let resolved_trk = if track_index_by_id.contains_key(track_ref) {
                    track_ref.to_owned()
                } else if let Some(&idx) = channel_to_track.get(track_ref) {
                    project.tracks[idx].id.clone()
                } else {
                    report.push(
                        LossSeverity::Warning,
                        LossDomain::Routing,
                        format!("Scene[{scene_id}].ClipSlot"),
                        format!("unresolved track IDREF '{track_ref}'"),
                        "skipped launcher slot",
                    );
                    continue;
                };
                if let Some(clip_el) = slot_el.child("Clip") {
                    let clip = parse_clip_element(
                        clip_el,
                        &resolved_trk,
                        &entries,
                        &mut asset_by_path,
                        &mut assets,
                        &mut clip_ids,
                        &mut report,
                    )?;
                    let slot_id = slot_el
                        .attr("id")
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("slot_{resolved_trk}_{scene_id}"));
                    project.launcher_slots.push(LauncherSlotIr {
                        id: slot_id,
                        track_id: resolved_trk,
                        scene_id: scene_id.clone(),
                        clip,
                    });
                }
            }
        }
    }

    resolve_clip_references(&mut project, &clip_ids.audio_timeline_owner)?;
    project.assets = assets;
    Ok((project, report))
}

fn collect_unique_ids(elem: &XmlElement, ids: &mut HashSet<String>) -> Result<()> {
    if let Some(id) = elem.attr("id") {
        if !id.is_empty() && !ids.insert(id.to_owned()) {
            return Err(InterchangeError::DuplicateId(format!(
                "duplicate XML id '{id}' on <{}>",
                elem.name
            )));
        }
    }
    for child in &elem.children {
        collect_unique_ids(child, ids)?;
    }
    Ok(())
}

fn parse_metadata(meta_el: &XmlElement, out: &mut ProjectMetadata) {
    for child in &meta_el.children {
        let text = child.text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        match child.name.as_str() {
            "Title" => out.title = Some(text),
            "Artist" => out.artist = Some(text),
            "Album" => out.album = Some(text),
            "Genre" => out.genre = Some(text),
            "Copyright" => out.copyright = Some(text),
            "Comment" => out.comment = Some(text),
            "Website" => out.website = Some(text),
            other => {
                out.extra.insert(other.to_owned(), text);
            }
        }
    }
}

fn parse_transport(transport_el: &XmlElement, out: &mut TransportIr, report: &mut LossReport) {
    if let Some(tempo_el) = transport_el.child("Tempo") {
        if let Some(bpm) = parse_f64_attr(tempo_el, "value") {
            let milli = (bpm * 1000.0).round().max(0.0) as u32;
            let (tempo, clamped) = MilliBpm::clamped(milli);
            if clamped {
                report.push(
                    LossSeverity::Approximated,
                    LossDomain::Timebase,
                    "Transport.Tempo",
                    format!("tempo {bpm} BPM clamped to Purloom bounds"),
                    format!("clamped to {} milli-BPM", tempo.0),
                );
            }
            out.tempo_points.push(TempoPoint {
                tick: Tick::ZERO,
                tempo,
            });
        }
    }
    if let Some(ta_el) = transport_el.child("TempoAutomation") {
        for pt_el in ta_el.children_named("RealPoint") {
            let time = parse_f64_attr(pt_el, "time").unwrap_or(0.0);
            let bpm = parse_f64_attr(pt_el, "value").unwrap_or(120.0);
            let milli = (bpm * 1000.0).round().max(0.0) as u32;
            let (tempo, _) = MilliBpm::clamped(milli);
            out.tempo_points.push(TempoPoint {
                tick: Tick::from_beats_f64(time),
                tempo,
            });
        }
    }
    if let Some(ts_el) = transport_el.child("TimeSignature") {
        let num = ts_el
            .attr("numerator")
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(4);
        let den = ts_el
            .attr("denominator")
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(4);
        out.time_signatures.push(TimeSigPoint {
            tick: Tick::ZERO,
            meter: Meter {
                numerator: num.max(1),
                denominator: den.max(1),
            },
        });
    }
    if let Some(tsa_el) = transport_el.child("TimeSignatureAutomation") {
        for pt_el in tsa_el.children_named("TimeSignaturePoint") {
            let time = parse_f64_attr(pt_el, "time").unwrap_or(0.0);
            let num = pt_el
                .attr("numerator")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(4);
            let den = pt_el
                .attr("denominator")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(4);
            out.time_signatures.push(TimeSigPoint {
                tick: Tick::from_beats_f64(time),
                meter: Meter {
                    numerator: num.max(1),
                    denominator: den.max(1),
                },
            });
        }
    }
    if let Some(markers_el) = transport_el.child("Markers") {
        for m_el in markers_el.children_named("Marker") {
            let time = parse_f64_attr(m_el, "time").unwrap_or(0.0);
            let name = m_el.attr("name").unwrap_or("").to_owned();
            out.markers.push(MarkerIr {
                tick: Tick::from_beats_f64(time),
                name,
                color: m_el.attr("color").map(str::to_owned),
            });
        }
    }
    if let Some(loop_el) = transport_el.child("Loop") {
        let start = parse_f64_attr(loop_el, "start").unwrap_or(0.0);
        let end = parse_f64_attr(loop_el, "end").unwrap_or(4.0);
        let enabled = loop_el.attr("enabled").map(|s| s == "true").unwrap_or(true);
        out.loop_range = Some(LoopRange {
            start: Tick::from_beats_f64(start),
            end: Tick::from_beats_f64(end),
            enabled,
        });
    }
    let _ = &KeySigPoint {
        tick: Tick::ZERO,
        fifths: 0,
        mode: 0,
    };
}

#[allow(clippy::too_many_arguments)]
fn parse_tracks_recursive(
    parent_el: &XmlElement,
    parent_track_id: Option<&str>,
    entries: &BTreeMap<String, Vec<u8>>,
    resolver: &dyn PluginResolver,
    tracks: &mut Vec<TrackIr>,
    track_index_by_id: &mut HashMap<String, usize>,
    channel_to_track: &mut HashMap<String, usize>,
    deferred_channel_dests: &mut Vec<(usize, String)>,
    deferred_sends: &mut Vec<(usize, String, SendIr)>,
    report: &mut LossReport,
) {
    for trk_el in parent_el.children_named("Track") {
        let id = trk_el.attr("id").unwrap_or_default().to_owned();
        let name = trk_el.attr("name").unwrap_or(&id).to_owned();
        let kind = parse_track_kind(trk_el);
        let color = trk_el.attr("color").map(str::to_owned);

        let mut channel = ChannelIr {
            id: format!("ch_{id}"),
            ..ChannelIr::default()
        };
        let mut devices = Vec::new();

        let trk_idx = tracks.len();
        if let Some(ch_el) = trk_el.child("Channel") {
            if let Some(ch_id) = ch_el.attr("id") {
                channel.id = ch_id.to_owned();
                channel_to_track.insert(ch_id.to_owned(), trk_idx);
            }
            channel.role = ch_el.attr("role").map(str::to_owned);
            if let Some(dest) = ch_el.attr("destination") {
                deferred_channel_dests.push((trk_idx, dest.to_owned()));
            }
            if let Some(vol_el) = ch_el.child("Volume") {
                channel.volume = parse_f64_attr(vol_el, "value").unwrap_or(1.0);
            }
            if let Some(pan_el) = ch_el.child("Pan") {
                channel.pan = parse_f64_attr(pan_el, "value").unwrap_or(0.0);
            }
            if let Some(mute_el) = ch_el.child("Mute") {
                channel.mute = mute_el.attr("value").is_some_and(|v| v == "true");
            }
            if let Some(solo_el) = ch_el.child("Solo") {
                channel.solo = solo_el.attr("value").is_some_and(|v| v == "true");
            }
            if let Some(sends_el) = ch_el.child("Sends") {
                for (s_idx, s_el) in sends_el.children_named("Send").enumerate() {
                    let s_id = s_el
                        .attr("id")
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("send_{id}_{s_idx}"));
                    if let Some(dest) = s_el.attr("destination") {
                        let tap = match s_el.attr("type").or_else(|| s_el.attr("tap")) {
                            Some("pre") | Some("PreFader") => SendTap::PreFader,
                            _ => SendTap::PostFader,
                        };
                        let gain = s_el
                            .child("Volume")
                            .and_then(|v| parse_f64_attr(v, "value"))
                            .or_else(|| parse_f64_attr(s_el, "volume"))
                            .unwrap_or(1.0);
                        let pan = s_el.child("Pan").and_then(|p| parse_f64_attr(p, "value"));
                        let enabled = s_el
                            .child("Enable")
                            .and_then(|e| e.attr("value"))
                            .map(|v| v == "true")
                            .unwrap_or(true);
                        deferred_sends.push((
                            trk_idx,
                            format!("Track[{id}].Send[{s_id}]"),
                            SendIr {
                                id: s_id,
                                destination_id: dest.to_owned(),
                                gain,
                                pan,
                                tap,
                                enabled,
                            },
                        ));
                    }
                }
            }
            if let Some(devs_el) = ch_el.child("Devices") {
                parse_devices(devs_el, &id, entries, resolver, &mut devices, report);
            }
        }
        if let Some(devs_el) = trk_el.child("Devices") {
            parse_devices(devs_el, &id, entries, resolver, &mut devices, report);
        }

        track_index_by_id.insert(id.clone(), trk_idx);
        tracks.push(TrackIr {
            id: id.clone(),
            name,
            kind,
            parent_id: parent_track_id.map(str::to_owned),
            color,
            channel,
            devices,
            clips: Vec::new(),
            automation_lanes: Vec::new(),
        });

        parse_tracks_recursive(
            trk_el,
            Some(&id),
            entries,
            resolver,
            tracks,
            track_index_by_id,
            channel_to_track,
            deferred_channel_dests,
            deferred_sends,
            report,
        );
    }
}

fn parse_track_kind(trk_el: &XmlElement) -> TrackKind {
    if let Some(ch) = trk_el.child("Channel") {
        if let Some(role) = ch.attr("role") {
            match role {
                "master" => return TrackKind::Master,
                "effect" => return TrackKind::Effect,
                "return" => return TrackKind::Return,
                "group" => return TrackKind::Group,
                "vca" => return TrackKind::Vca,
                _ => {}
            }
        }
    }
    match trk_el.attr("contentType") {
        Some("audio") => TrackKind::Audio,
        Some("notes") => TrackKind::Notes,
        Some("audio notes") | Some("hybrid") => TrackKind::Hybrid,
        Some("tracks") => TrackKind::Group,
        _ => TrackKind::Hybrid,
    }
}

fn parse_devices(
    devs_el: &XmlElement,
    track_id: &str,
    entries: &BTreeMap<String, Vec<u8>>,
    resolver: &dyn PluginResolver,
    devices: &mut Vec<DeviceIr>,
    report: &mut LossReport,
) {
    for (idx, dev_el) in devs_el.children.iter().enumerate() {
        let dev_id = dev_el
            .attr("id")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("dev_{track_id}_{idx}"));
        let dev_name = dev_el
            .attr("deviceName")
            .or_else(|| dev_el.attr("name"))
            .unwrap_or(&dev_el.name)
            .to_owned();
        let enabled = dev_el
            .attr("enabled")
            .map(|v| v == "true")
            .or_else(|| {
                dev_el
                    .child("Enabled")
                    .and_then(|e| e.attr("value"))
                    .map(|v| v == "true")
            })
            .unwrap_or(true);
        let params = parse_device_params(dev_el);

        match dev_el.name.as_str() {
            "Equalizer" => {
                devices.push(DeviceIr::Builtin(BuiltinDeviceIr {
                    id: dev_id,
                    kind: "purloom.peq".to_owned(),
                    dawproject_role: "Equalizer".to_owned(),
                    name: dev_name,
                    enabled,
                    params,
                }));
            }
            "Gain" | "Utility" => {
                devices.push(DeviceIr::Builtin(BuiltinDeviceIr {
                    id: dev_id,
                    kind: "purloom.gain".to_owned(),
                    dawproject_role: dev_el.name.clone(),
                    name: dev_name,
                    enabled,
                    params,
                }));
            }
            "Compressor" | "Limiter" | "NoiseGate" => {
                let kind = match dev_el.name.as_str() {
                    "Compressor" => "purloom.compressor",
                    "Limiter" => "purloom.limiter",
                    _ => "purloom.noisegate",
                };
                report.push(
                    LossSeverity::Approximated,
                    LossDomain::Device,
                    format!("Track[{track_id}].Device[{dev_id}]"),
                    format!(
                        "DAWproject built-in <{}> parameter curves approximated for {kind}",
                        dev_el.name
                    ),
                    format!("mapped to {kind} BuiltinDeviceIr"),
                );
                devices.push(DeviceIr::Builtin(BuiltinDeviceIr {
                    id: dev_id,
                    kind: kind.to_owned(),
                    dawproject_role: dev_el.name.clone(),
                    name: dev_name,
                    enabled,
                    params,
                }));
            }
            "ClapPlugin" | "Vst3Plugin" | "AuPlugin" => {
                let format = match dev_el.name.as_str() {
                    "ClapPlugin" => PluginFormat::Clap,
                    "Vst3Plugin" => PluginFormat::Vst3,
                    _ => PluginFormat::Au,
                };
                let plugin_id = dev_el
                    .attr("pluginID")
                    .or_else(|| dev_el.attr("pluginId"))
                    .unwrap_or("unknown")
                    .to_owned();
                let vendor = dev_el
                    .attr("deviceVendor")
                    .or_else(|| dev_el.attr("vendor"))
                    .map(str::to_owned);
                let version = dev_el
                    .attr("deviceVersion")
                    .or_else(|| dev_el.attr("version"))
                    .map(str::to_owned);
                let state_path = dev_el
                    .child("State")
                    .and_then(|s| s.attr("path"))
                    .map(str::to_owned);
                let opaque_state = if let Some(ref sp) = state_path {
                    if let Some(bytes) = entries.get(sp) {
                        bytes.clone()
                    } else {
                        report.push(
                            LossSeverity::Warning,
                            LossDomain::PluginState,
                            format!("Track[{track_id}].Device[{dev_id}].State"),
                            format!("plugin state archive entry '{sp}' missing from ZIP"),
                            "preserved empty opaque_state",
                        );
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };

                let availability = resolver.resolve(&format, &plugin_id);
                if availability == PluginAvailability::Unavailable {
                    report.push(
                        LossSeverity::Warning,
                        LossDomain::PluginState,
                        format!("Track[{track_id}].Device[{dev_id}]"),
                        format!(
                            "{format:?} plugin '{dev_name}' ({plugin_id}) is unavailable on this host"
                        ),
                        "preserved inactive MissingPluginPlaceholder with BLAKE3 opaque state",
                    );
                }
                devices.push(DeviceIr::MissingPlugin(MissingPluginPlaceholder::new(
                    dev_id,
                    format,
                    plugin_id,
                    dev_name,
                    vendor,
                    version,
                    enabled,
                    opaque_state,
                    state_path,
                    params,
                )));
            }
            other => {
                report.push(
                    LossSeverity::Warning,
                    LossDomain::Device,
                    format!("Track[{track_id}].Device[{dev_id}]"),
                    format!("unsupported DAWproject device <{other}>"),
                    "preserved as MissingPluginPlaceholder",
                );
                devices.push(DeviceIr::MissingPlugin(MissingPluginPlaceholder::new(
                    dev_id,
                    PluginFormat::Unknown(other.to_owned()),
                    other,
                    dev_name,
                    None,
                    None,
                    enabled,
                    Vec::new(),
                    None,
                    params,
                )));
            }
        }
    }
}

fn parse_device_params(dev_el: &XmlElement) -> Vec<PluginParamBinding> {
    let mut out = Vec::new();
    let container = dev_el.child("Parameters").unwrap_or(dev_el);
    for child in &container.children {
        if matches!(
            child.name.as_str(),
            "RealParameter" | "BoolParameter" | "EnumParameter" | "Parameter"
        ) {
            if let Some(id) = child.attr("id") {
                out.push(PluginParamBinding {
                    id: id.to_owned(),
                    name: child.attr("name").unwrap_or(id).to_owned(),
                    value: parse_f64_attr(child, "value"),
                    min: parse_f64_attr(child, "min"),
                    max: parse_f64_attr(child, "max"),
                    unit: child.attr("unit").map(str::to_owned),
                });
            }
        }
    }
    out
}

struct ClipImportIds<'a> {
    xml_ids: &'a HashSet<String>,
    next_generated: usize,
    audio_timeline_owner: HashMap<String, String>,
}

impl ClipImportIds<'_> {
    fn register_audio_timeline(&mut self, timeline: &XmlElement, clip_id: &str) {
        if let Some(id) = timeline.attr("id").filter(|id| !id.is_empty()) {
            self.audio_timeline_owner
                .insert(id.to_owned(), clip_id.to_owned());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_arrangement(
    arr_el: &XmlElement,
    entries: &BTreeMap<String, Vec<u8>>,
    track_index_by_id: &HashMap<String, usize>,
    tracks: &mut [TrackIr],
    asset_by_path: &mut HashMap<String, String>,
    assets: &mut Vec<AssetIr>,
    clip_ids: &mut ClipImportIds<'_>,
    report: &mut LossReport,
) -> Result<()> {
    let lanes = arr_el.children_named("Lanes").flat_map(|outer| {
        let nested = outer.attr("track").is_none() && outer.child("Lanes").is_some();
        let has_events = outer
            .children
            .iter()
            .any(|child| matches!(child.name.as_str(), "Clip" | "Clips" | "Points"));
        std::iter::once(outer)
            .filter(move |_| !nested || has_events)
            .chain(outer.children_named("Lanes").filter(move |_| nested))
    });
    for lanes_el in lanes {
        let trk_id = lanes_el.attr("track").unwrap_or_default();
        let trk_idx = match track_index_by_id.get(trk_id).copied() {
            Some(i) => i,
            None => {
                if let Some(first) = tracks.first().map(|_| 0) {
                    report.push(
                        LossSeverity::Warning,
                        LossDomain::Routing,
                        format!("Arrangement.Lanes(track={trk_id})"),
                        format!("unresolved track IDREF '{trk_id}' on <Lanes>"),
                        "assigned to Track 0",
                    );
                    first
                } else {
                    continue;
                }
            }
        };
        let resolved_trk_id = tracks[trk_idx].id.clone();

        for clips_el in lanes_el.children_named("Clips") {
            for clip_el in clips_el.children_named("Clip") {
                let clip = parse_clip_element(
                    clip_el,
                    &resolved_trk_id,
                    entries,
                    asset_by_path,
                    assets,
                    clip_ids,
                    report,
                )?;
                tracks[trk_idx].clips.push(clip);
            }
        }
        for clip_el in lanes_el.children_named("Clip") {
            let clip = parse_clip_element(
                clip_el,
                &resolved_trk_id,
                entries,
                asset_by_path,
                assets,
                clip_ids,
                report,
            )?;
            tracks[trk_idx].clips.push(clip);
        }

        for pts_el in lanes_el.children_named("Points") {
            if let Some(lane) = parse_automation_points(pts_el, clip_ids.xml_ids, report)? {
                tracks[trk_idx].automation_lanes.push(lane);
            }
        }
    }
    Ok(())
}

fn parse_clip_element(
    clip_el: &XmlElement,
    track_id: &str,
    entries: &BTreeMap<String, Vec<u8>>,
    asset_by_path: &mut HashMap<String, String>,
    assets: &mut Vec<AssetIr>,
    clip_ids: &mut ClipImportIds<'_>,
    report: &mut LossReport,
) -> Result<ClipIr> {
    let id = match clip_el.attr("id").filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => loop {
            let id = format!("clip_{}", clip_ids.next_generated);
            clip_ids.next_generated += 1;
            if !clip_ids.xml_ids.contains(&id) {
                break id;
            }
        },
    };
    let name = clip_el.attr("name").map(str::to_owned);
    let start = Tick::from_beats_f64(parse_f64_attr(clip_el, "time").unwrap_or(0.0));
    let length = Tick::from_beats_f64(parse_f64_attr(clip_el, "duration").unwrap_or(4.0));
    let loop_start = parse_f64_attr(clip_el, "loopStart").map(Tick::from_beats_f64);
    let loop_end = parse_f64_attr(clip_el, "loopEnd").map(Tick::from_beats_f64);
    let reference_clip_id = clip_el.attr("reference").map(str::to_owned);

    let mut warp_markers = Vec::new();
    let content = if let Some(ref_id) = &reference_clip_id {
        if !clip_ids.xml_ids.contains(ref_id) {
            return Err(InterchangeError::UnresolvedIdRef(format!(
                "Clip[{id}] references missing timeline or legacy Clip id '{ref_id}'"
            )));
        }
        ClipContent::Empty
    } else if let Some(notes_el) = clip_el.child("Notes") {
        let mut notes = Vec::new();
        for (n_idx, n_el) in notes_el.children_named("Note").enumerate() {
            let t = Tick::from_beats_f64(parse_f64_attr(n_el, "time").unwrap_or(0.0));
            let d = Tick::from_beats_f64(parse_f64_attr(n_el, "duration").unwrap_or(0.25));
            let key = n_el
                .attr("key")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(60)
                & 0x7F;
            let vel_norm = parse_f64_attr(n_el, "vel").unwrap_or(0.8).clamp(0.0, 1.0);
            let rel_norm = parse_f64_attr(n_el, "rel").unwrap_or(0.0).clamp(0.0, 1.0);
            let mut expr_lanes = Vec::new();
            if let Some(sub_lanes) = n_el.child("Lanes") {
                for p_el in sub_lanes.children_named("Points") {
                    if let Some(expr_lane) = parse_note_expression_points(p_el) {
                        expr_lanes.push(expr_lane);
                    }
                }
            }
            notes.push(NoteIr {
                id: n_el
                    .attr("id")
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{id}_n_{n_idx}")),
                start: t,
                length: d,
                key,
                velocity_u16: (vel_norm * f64::from(u16::MAX)).round() as u16,
                release_velocity_u16: (rel_norm * f64::from(u16::MAX)).round() as u16,
                attr_type: 0,
                attr_data: 0,
                pitch_7_9: None,
                channel: n_el
                    .attr("channel")
                    .and_then(|s| s.parse::<u8>().ok())
                    .unwrap_or(0)
                    & 0x0F,
                group: 0,
                expression_lanes: expr_lanes,
            });
        }
        let mut auto = Vec::new();
        if let Some(sub_lanes) = clip_el.child("Lanes") {
            for pts_el in sub_lanes.children_named("Points") {
                if let Some(lane) = parse_automation_points(pts_el, clip_ids.xml_ids, report)? {
                    auto.push(lane);
                }
            }
        }
        ClipContent::Notes {
            notes,
            automation: auto,
        }
    } else if let Some(warps_el) = clip_el.child("Warps") {
        let time_unit = parse_time_unit(warps_el.attr("contentTimeUnit"));
        for w_el in warps_el.children_named("Warp") {
            let beat_time = parse_f64_attr(w_el, "time").unwrap_or(0.0);
            let source_time = parse_f64_attr(w_el, "contentTime").unwrap_or(0.0);
            warp_markers.push(WarpMarkerIr {
                source_time,
                beat_time,
                time_unit,
            });
        }
        if let Some(audio_el) = warps_el.child("Audio") {
            clip_ids.register_audio_timeline(warps_el, &id);
            ClipContent::Audio(parse_audio_element(
                audio_el,
                time_unit,
                entries,
                asset_by_path,
                assets,
                report,
            ))
        } else {
            ClipContent::Empty
        }
    } else if let Some(audio_el) = clip_el.child("Audio") {
        clip_ids.register_audio_timeline(audio_el, &id);
        let time_unit = parse_time_unit(audio_el.attr("timeUnit"));
        ClipContent::Audio(parse_audio_element(
            audio_el,
            time_unit,
            entries,
            asset_by_path,
            assets,
            report,
        ))
    } else if let Some(clips_el) = clip_el.child("Clips") {
        let mut children = Vec::new();
        for c_el in clips_el.children_named("Clip") {
            children.push(parse_clip_element(
                c_el,
                track_id,
                entries,
                asset_by_path,
                assets,
                clip_ids,
                report,
            )?);
        }
        ClipContent::Container(children)
    } else {
        ClipContent::Empty
    };

    Ok(ClipIr {
        id,
        name,
        track_id: track_id.to_owned(),
        link_id: None,
        reference_clip_id,
        muted: matches!(clip_el.attr("enable").map(str::trim), Some("false" | "0")),
        start,
        length,
        loop_start,
        loop_end,
        content,
        warp_markers,
    })
}

fn resolve_clip_references(
    project: &mut InterchangeProject,
    audio_timeline_owner: &HashMap<String, String>,
) -> Result<()> {
    let mut pending: Vec<_> = project
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .chain(project.launcher_slots.iter().map(|slot| &slot.clip))
        .collect();
    let mut aliases: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut sources = Vec::new();
    while let Some(clip) = pending.pop() {
        if let Some(target) = &clip.reference_clip_id {
            let target = audio_timeline_owner.get(target).unwrap_or(target);
            aliases.entry(target).or_default().push(&clip.id);
        } else {
            sources.push(clip);
            if let ClipContent::Container(children) = &clip.content {
                pending.extend(children);
            }
        }
    }
    if aliases.is_empty() {
        return Ok(());
    }

    let mut links = HashMap::new();
    let mut contents = HashMap::new();
    for source in sources {
        let Some(mut chain) = aliases.remove(source.id.as_str()) else {
            continue;
        };
        if matches!(source.content, ClipContent::Empty) {
            return Err(InterchangeError::UnresolvedIdRef(format!(
                "referenced Clip[{}] has no supported content",
                source.id
            )));
        }
        let link = ClipLinkId(contents.len() as u64 + 1);
        contents.insert(link, (source.content.clone(), source.warp_markers.clone()));
        links.insert(source.id.clone(), link);
        while let Some(alias) = chain.pop() {
            links.insert(alias.to_owned(), link);
            if let Some(followers) = aliases.remove(alias) {
                chain.extend(followers);
            }
        }
    }
    if let Some(target) = aliases.keys().min() {
        return Err(InterchangeError::UnresolvedIdRef(format!(
            "cyclic or unresolved Clip reference '{target}'"
        )));
    }

    let mut pending: Vec<_> = project
        .tracks
        .iter_mut()
        .flat_map(|t| &mut t.clips)
        .chain(project.launcher_slots.iter_mut().map(|slot| &mut slot.clip))
        .map(|clip| (clip, 0))
        .collect();
    let mut expanded = 0;
    while let Some((clip, depth)) = pending.pop() {
        expanded += 1;
        if depth >= crate::xml::MAX_XML_DEPTH || expanded > crate::xml::MAX_XML_NODES {
            return Err(InterchangeError::UnresolvedIdRef(format!(
                "cyclic or oversized Clip container at '{}'",
                clip.id
            )));
        }
        if let Some(&link) = links.get(&clip.id) {
            clip.link_id = Some(link);
            if let Some(target) = &mut clip.reference_clip_id {
                if let Some(owner) = audio_timeline_owner.get(target) {
                    target.clone_from(owner);
                }
                (clip.content, clip.warp_markers) = contents[&link].clone();
            }
        }
        if let ClipContent::Container(children) = &mut clip.content {
            pending.extend(children.iter_mut().map(|child| (child, depth + 1)));
        }
    }
    Ok(())
}

fn parse_time_unit(attr: Option<&str>) -> TimeUnit {
    match attr {
        Some("seconds") => TimeUnit::Seconds,
        _ => TimeUnit::Beats,
    }
}

fn parse_audio_element(
    audio_el: &XmlElement,
    time_unit: TimeUnit,
    entries: &BTreeMap<String, Vec<u8>>,
    asset_by_path: &mut HashMap<String, String>,
    assets: &mut Vec<AssetIr>,
    report: &mut LossReport,
) -> AudioClipIr {
    let file_path = audio_el
        .child("File")
        .and_then(|f| f.attr("path"))
        .unwrap_or("")
        .to_owned();
    let asset_id = if let Some(existing) = asset_by_path.get(&file_path) {
        existing.clone()
    } else {
        let aid = format!("asset_{}", assets.len() + 1);
        let bytes = if let Some(b) = entries.get(&file_path) {
            b.clone()
        } else {
            if !file_path.is_empty() {
                report.push(
                    LossSeverity::Warning,
                    LossDomain::Asset,
                    format!("Audio.File(path={file_path})"),
                    format!("archived audio asset '{file_path}' not found in ZIP"),
                    "created placeholder empty AssetIr",
                );
            }
            Vec::new()
        };
        let orig_name = file_path
            .rsplit('/')
            .next()
            .unwrap_or(&file_path)
            .to_owned();
        assets.push(AssetIr::new(
            aid.clone(),
            &file_path,
            orig_name,
            None,
            bytes,
        ));
        asset_by_path.insert(file_path, aid.clone());
        aid
    };

    AudioClipIr {
        asset_id,
        sample_rate: audio_el
            .attr("sampleRate")
            .and_then(|s| s.parse::<u32>().ok()),
        channels: audio_el
            .attr("channels")
            .and_then(|s| s.parse::<u16>().ok()),
        source_offset_seconds: parse_f64_attr(audio_el, "sourceStart").unwrap_or(0.0),
        duration_seconds: parse_f64_attr(audio_el, "duration").unwrap_or(0.0),
        gain_db: parse_f64_attr(audio_el, "gain").unwrap_or(0.0),
        time_unit,
    }
}

fn parse_note_expression_points(pts_el: &XmlElement) -> Option<NoteExpressionLane> {
    let expr_attr = pts_el
        .child("Target")
        .and_then(|t| t.attr("expression"))
        .or_else(|| pts_el.attr("expression"))?;
    let kind = match expr_attr {
        "pitch" | "pitchBend" => NoteExpressionKind::PerNotePitchBend,
        "timbre" => NoteExpressionKind::Timbre,
        "pressure" | "polyPressure" => NoteExpressionKind::PolyPressure,
        "gain" => NoteExpressionKind::Gain,
        "pan" => NoteExpressionKind::Pan,
        _ => return None,
    };
    let mut points = Vec::new();
    for pt_el in &pts_el.children {
        if pt_el.name == "RealPoint" {
            let offset = Tick::from_beats_f64(parse_f64_attr(pt_el, "time").unwrap_or(0.0));
            let norm = parse_f64_attr(pt_el, "value").unwrap_or(0.0);
            let value_u32 = (norm.clamp(0.0, 1.0) * f64::from(u32::MAX)).round() as u32;
            points.push(NoteExpressionPoint {
                offset,
                value_u32,
                normalized: norm,
            });
        }
    }
    Some(NoteExpressionLane { kind, points })
}

fn parse_automation_points(
    pts_el: &XmlElement,
    id_table: &HashSet<String>,
    report: &mut LossReport,
) -> Result<Option<AutomationLaneIr>> {
    let target_el = pts_el.child("Target");
    let param_ref = target_el.and_then(|t| t.attr("parameter"));
    if let Some(pid) = param_ref {
        if !id_table.contains(pid) {
            report.push(
                LossSeverity::Warning,
                LossDomain::Automation,
                format!("Points.Target(parameter={pid})"),
                format!("unresolved automation target IDREF '{pid}'"),
                "dropped orphan automation lane",
            );
            return Ok(None);
        }
    }

    let lane_id = pts_el
        .attr("id")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("lane_{}", param_ref.unwrap_or("anon")));
    let unit = pts_el.attr("unit").map(str::to_owned);
    let mut points = Vec::new();

    for child in &pts_el.children {
        match child.name.as_str() {
            "RealPoint" => {
                let time = Tick::from_beats_f64(parse_f64_attr(child, "time").unwrap_or(0.0));
                let value = parse_f64_attr(child, "value").unwrap_or(0.0);
                let shape = match child.attr("interpolation") {
                    Some("hold") => AutomationCurveShape::Hold,
                    _ => AutomationCurveShape::Linear,
                };
                points.push(AutomationPointIr {
                    time,
                    value,
                    raw_u32: None,
                    shape,
                });
            }
            "BoolPoint" => {
                let time = Tick::from_beats_f64(parse_f64_attr(child, "time").unwrap_or(0.0));
                let value = if child.attr("value") == Some("true") {
                    1.0
                } else {
                    0.0
                };
                points.push(AutomationPointIr {
                    time,
                    value,
                    raw_u32: None,
                    shape: AutomationCurveShape::Hold,
                });
            }
            "EnumPoint" => {
                let time = Tick::from_beats_f64(parse_f64_attr(child, "time").unwrap_or(0.0));
                let value = parse_f64_attr(child, "value").unwrap_or(0.0);
                points.push(AutomationPointIr {
                    time,
                    value,
                    raw_u32: None,
                    shape: AutomationCurveShape::Hold,
                });
            }
            _ => {}
        }
    }

    Ok(Some(AutomationLaneIr {
        id: lane_id,
        target: AutomationTargetIr {
            target_id: param_ref.map(str::to_owned),
            track_id: None,
            device_id: None,
            param_id: param_ref.map(str::to_owned),
            channel: None,
            group: None,
            cc: None,
            rpn: None,
            nrpn: None,
            kind: AutomationTargetKind::Parameter,
        },
        unit,
        points,
    }))
}

fn parse_f64_attr(el: &XmlElement, key: &str) -> Option<f64> {
    el.attr(key).and_then(|s| s.parse::<f64>().ok())
}

pub fn export_dawproject_bytes(project: &InterchangeProject) -> Result<(Vec<u8>, LossReport)> {
    let mut report = LossReport::new();
    let mut zip_entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    let mut root = XmlElement::new("Project");
    root.attributes.insert(
        "version".to_owned(),
        if project.schema_version.is_empty() {
            "1.0".to_owned()
        } else {
            project.schema_version.clone()
        },
    );

    let mut app_el = XmlElement::new("Application");
    app_el
        .attributes
        .insert("name".to_owned(), project.application.name.clone());
    app_el
        .attributes
        .insert("version".to_owned(), project.application.version.clone());
    root.children.push(app_el);

    let mut transport_el = XmlElement::new("Transport");
    if let Some(first_tempo) = project.transport.tempo_points.first() {
        let mut t_el = XmlElement::new("Tempo");
        t_el.attributes.insert(
            "value".to_owned(),
            format!("{:.6}", first_tempo.tempo.as_bpm_f64()),
        );
        transport_el.children.push(t_el);
    }
    if project.transport.tempo_points.len() > 1 {
        let mut ta_el = XmlElement::new("TempoAutomation");
        for pt in &project.transport.tempo_points {
            let mut p = XmlElement::new("RealPoint");
            p.attributes
                .insert("time".to_owned(), format!("{:.6}", pt.tick.to_beats_f64()));
            p.attributes
                .insert("value".to_owned(), format!("{:.6}", pt.tempo.as_bpm_f64()));
            ta_el.children.push(p);
        }
        transport_el.children.push(ta_el);
    }
    if let Some(first_ts) = project.transport.time_signatures.first() {
        let mut ts_el = XmlElement::new("TimeSignature");
        ts_el
            .attributes
            .insert("numerator".to_owned(), first_ts.meter.numerator.to_string());
        ts_el.attributes.insert(
            "denominator".to_owned(),
            first_ts.meter.denominator.to_string(),
        );
        transport_el.children.push(ts_el);
    }
    if let Some(lr) = project.transport.loop_range {
        let mut l_el = XmlElement::new("Loop");
        l_el.attributes.insert(
            "start".to_owned(),
            format!("{:.6}", lr.start.to_beats_f64()),
        );
        l_el.attributes
            .insert("end".to_owned(), format!("{:.6}", lr.end.to_beats_f64()));
        l_el.attributes
            .insert("enabled".to_owned(), lr.enabled.to_string());
        transport_el.children.push(l_el);
    }
    if !project.transport.markers.is_empty() {
        let mut ms = XmlElement::new("Markers");
        for m in &project.transport.markers {
            let mut mel = XmlElement::new("Marker");
            mel.attributes
                .insert("time".to_owned(), format!("{:.6}", m.tick.to_beats_f64()));
            mel.attributes.insert("name".to_owned(), m.name.clone());
            if let Some(c) = &m.color {
                mel.attributes.insert("color".to_owned(), c.clone());
            }
            ms.children.push(mel);
        }
        transport_el.children.push(ms);
    }
    root.children.push(transport_el);

    let mut asset_path_by_id: HashMap<String, String> = HashMap::new();
    let mut hash_to_archive_path: HashMap<[u8; 32], String> = HashMap::new();
    for (idx, asset) in project.assets.iter().enumerate() {
        let path = if let Some(existing_path) = hash_to_archive_path.get(&asset.blake3_hash) {
            existing_path.clone()
        } else {
            let p = if asset.archive_path.is_empty() {
                format!("audio/asset_{}_{}.wav", idx + 1, asset.original_name)
            } else {
                asset.archive_path.clone()
            };
            hash_to_archive_path.insert(asset.blake3_hash, p.clone());
            zip_entries.insert(p.clone(), asset.bytes.clone());
            p
        };
        asset_path_by_id.insert(asset.id.clone(), path);
    }

    let mut structure_el = XmlElement::new("Structure");
    let mut used_ids = HashSet::new();
    let mut seq_counter = 1usize;

    for trk in &project.tracks {
        let trk_id = ensure_unique_id(&trk.id, "trk", &mut used_ids, &mut seq_counter);
        let mut trk_el = XmlElement::new("Track");
        trk_el.attributes.insert("id".to_owned(), trk_id);
        trk_el
            .attributes
            .insert("name".to_owned(), trk.name.clone());
        let content_type = match trk.kind {
            TrackKind::Audio => "audio",
            TrackKind::Notes => "notes",
            TrackKind::Group => "tracks",
            _ => "audio notes",
        };
        trk_el
            .attributes
            .insert("contentType".to_owned(), content_type.to_owned());
        if let Some(color) = &trk.color {
            trk_el.attributes.insert("color".to_owned(), color.clone());
        }

        let mut ch_el = XmlElement::new("Channel");
        let ch_id = ensure_unique_id(&trk.channel.id, "ch", &mut used_ids, &mut seq_counter);
        ch_el.attributes.insert("id".to_owned(), ch_id);
        let role = match trk.kind {
            TrackKind::Master => Some("master"),
            TrackKind::Effect => Some("effect"),
            TrackKind::Return => Some("return"),
            TrackKind::Group => Some("group"),
            TrackKind::Vca => Some("vca"),
            _ => trk.channel.role.as_deref(),
        };
        if let Some(r) = role {
            ch_el.attributes.insert("role".to_owned(), r.to_owned());
        }
        if let Some(dest) = &trk.channel.destination_id {
            ch_el
                .attributes
                .insert("destination".to_owned(), dest.clone());
        }

        let mut vol = XmlElement::new("Volume");
        vol.attributes
            .insert("value".to_owned(), format!("{:.6}", trk.channel.volume));
        ch_el.children.push(vol);

        let mut pan = XmlElement::new("Pan");
        pan.attributes
            .insert("value".to_owned(), format!("{:.6}", trk.channel.pan));
        ch_el.children.push(pan);

        let mut mute = XmlElement::new("Mute");
        mute.attributes
            .insert("value".to_owned(), trk.channel.mute.to_string());
        ch_el.children.push(mute);

        let mut solo = XmlElement::new("Solo");
        solo.attributes
            .insert("value".to_owned(), trk.channel.solo.to_string());
        ch_el.children.push(solo);

        if !trk.channel.sends.is_empty() {
            let mut sends_el = XmlElement::new("Sends");
            for s in &trk.channel.sends {
                let mut s_el = XmlElement::new("Send");
                let sid = ensure_unique_id(&s.id, "send", &mut used_ids, &mut seq_counter);
                s_el.attributes.insert("id".to_owned(), sid);
                s_el.attributes
                    .insert("destination".to_owned(), s.destination_id.clone());
                s_el.attributes.insert(
                    "type".to_owned(),
                    match s.tap {
                        SendTap::PreFader => "pre".to_owned(),
                        SendTap::PostFader => "post".to_owned(),
                    },
                );
                let mut sv = XmlElement::new("Volume");
                sv.attributes
                    .insert("value".to_owned(), format!("{:.6}", s.gain));
                s_el.children.push(sv);
                sends_el.children.push(s_el);
            }
            ch_el.children.push(sends_el);
        }

        if !trk.devices.is_empty() {
            let mut devs_el = XmlElement::new("Devices");
            for dev in &trk.devices {
                devs_el.children.push(encode_device_xml(
                    dev,
                    &mut used_ids,
                    &mut seq_counter,
                    &mut zip_entries,
                    &mut report,
                ));
            }
            ch_el.children.push(devs_el);
        }

        trk_el.children.push(ch_el);
        structure_el.children.push(trk_el);
    }
    root.children.push(structure_el);

    // Arrangement + ClipLinkId deduplication (emit shared clip content once + reference thereafter)
    let mut arr_el = XmlElement::new("Arrangement");
    let mut emitted_link_sources = HashMap::new();
    for trk in &project.tracks {
        if trk.clips.is_empty() && trk.automation_lanes.is_empty() {
            continue;
        }
        let mut lanes_el = XmlElement::new("Lanes");
        lanes_el
            .attributes
            .insert("track".to_owned(), trk.id.clone());
        if !trk.clips.is_empty() {
            let mut clips_el = XmlElement::new("Clips");
            for clip in &trk.clips {
                clips_el.children.push(encode_clip_xml(
                    clip,
                    &asset_path_by_id,
                    &mut emitted_link_sources,
                    &mut used_ids,
                    &mut seq_counter,
                    &mut report,
                ));
            }
            lanes_el.children.push(clips_el);
        }
        for lane in &trk.automation_lanes {
            lanes_el.children.push(encode_automation_lane_xml(
                lane,
                &mut used_ids,
                &mut seq_counter,
            ));
        }
        arr_el.children.push(lanes_el);
    }
    root.children.push(arr_el);

    if !project.scenes.is_empty() {
        let mut scenes_el = XmlElement::new("Scenes");
        for scene in &project.scenes {
            let sid = ensure_unique_id(&scene.id, "scene", &mut used_ids, &mut seq_counter);
            let mut s_el = XmlElement::new("Scene");
            s_el.attributes.insert("id".to_owned(), sid.clone());
            s_el.attributes
                .insert("name".to_owned(), scene.name.clone());
            for slot in project
                .launcher_slots
                .iter()
                .filter(|sl| sl.scene_id == scene.id)
            {
                let mut slot_el = XmlElement::new("ClipSlot");
                slot_el
                    .attributes
                    .insert("track".to_owned(), slot.track_id.clone());
                slot_el.children.push(encode_clip_xml(
                    &slot.clip,
                    &asset_path_by_id,
                    &mut emitted_link_sources,
                    &mut used_ids,
                    &mut seq_counter,
                    &mut report,
                ));
                s_el.children.push(slot_el);
            }
            scenes_el.children.push(s_el);
        }
        root.children.push(scenes_el);
    }

    let mut meta_el = XmlElement::new("MetaData");
    for (tag, val_opt) in [
        ("Title", &project.metadata.title),
        ("Artist", &project.metadata.artist),
        ("Album", &project.metadata.album),
        ("Genre", &project.metadata.genre),
        ("Copyright", &project.metadata.copyright),
        ("Comment", &project.metadata.comment),
        ("Website", &project.metadata.website),
    ] {
        if let Some(v) = val_opt {
            let mut child = XmlElement::new(tag);
            child.text = v.clone();
            meta_el.children.push(child);
        }
    }
    for (k, v) in &project.metadata.extra {
        let mut child = XmlElement::new(k);
        child.text = v.clone();
        meta_el.children.push(child);
    }

    if emitted_link_sources
        .values()
        .any(|(_, source)| matches!(source.content, ClipContent::Audio(_)))
    {
        assign_audio_timeline_idrefs(&mut root, &mut used_ids);
    }

    let project_xml_str = write_xml_document(&root);
    let metadata_xml_str = write_xml_document(&meta_el);

    // Structural XML validation BEFORE archive serialization/publish
    let parsed_proj = parse_xml(&project_xml_str)?;
    let parsed_meta = parse_xml(&metadata_xml_str)?;
    validate_dawproject_structure(&parsed_proj, Some(&parsed_meta))?;

    zip_entries.insert("project.xml".to_owned(), project_xml_str.into_bytes());
    zip_entries.insert("metadata.xml".to_owned(), metadata_xml_str.into_bytes());

    let archive = write_zip_entries(
        zip_entries.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
        ZipMethod::Deflate,
    )?;

    Ok((archive, report))
}

/// Replaces a regular archive, never an unrelated staging file or a destination link.
pub fn export_dawproject_file(dest: &Path, project: &InterchangeProject) -> Result<LossReport> {
    let (archive_bytes, report) = export_dawproject_bytes(project)?;
    write_archive(dest, &archive_bytes)
        .map_err(|err| InterchangeError::AtomicExportFailed(err.to_string()))?;
    Ok(report)
}

fn write_archive(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};

    match fs::symlink_metadata(dest) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(Error::new(ErrorKind::InvalidInput, "not a regular archive"));
        }
        Err(err) if err.kind() != ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let (stage, mut file) = create_archive_stage(dest)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&stage, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

fn create_archive_stage(dest: &Path) -> std::io::Result<(PathBuf, File)> {
    use std::io::{Error, ErrorKind};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SERIAL: AtomicU64 = AtomicU64::new(0);
    for _ in 0..1_024 {
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let stage =
            dest.with_file_name(format!(".purloom-{}-{serial}.partial", std::process::id()));
        if stage.file_name() == dest.file_name() {
            continue;
        }
        match File::create_new(&stage) {
            Ok(file) => return Ok((stage, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(Error::new(
        ErrorKind::AlreadyExists,
        "no free archive staging name",
    ))
}

fn ensure_unique_id(
    candidate: &str,
    prefix: &str,
    used: &mut HashSet<String>,
    counter: &mut usize,
) -> String {
    if !candidate.is_empty() && used.insert(candidate.to_owned()) {
        return candidate.to_owned();
    }
    loop {
        let next = format!("{prefix}_{}", *counter);
        *counter += 1;
        if used.insert(next.clone()) {
            return next;
        }
    }
}

fn assign_audio_timeline_idrefs(root: &mut XmlElement, used_ids: &mut HashSet<String>) {
    let mut targets = HashSet::new();
    let mut pending = vec![&*root];
    while let Some(element) = pending.pop() {
        if let Some(id) = element.attr("id").filter(|id| !used_ids.contains(*id)) {
            used_ids.insert(id.to_owned());
        }
        if let Some(target) = element.attr("reference").filter(|_| element.name == "Clip") {
            targets.insert(target.to_owned());
        }
        pending.extend(&element.children);
    }
    if targets.is_empty() {
        return;
    }

    let mut timeline_by_clip = HashMap::new();
    let mut next = 1;
    let mut pending = vec![&mut *root];
    while let Some(element) = pending.pop() {
        if let Some(id) = element
            .attributes
            .get("id")
            .filter(|id| element.name == "Clip" && targets.contains(*id))
        {
            if let Some(timeline) = element
                .children
                .iter_mut()
                .find(|child| matches!(child.name.as_str(), "Audio" | "Warps"))
            {
                let timeline_id = ensure_unique_id("", "timeline", used_ids, &mut next);
                timeline
                    .attributes
                    .insert("id".to_owned(), timeline_id.clone());
                timeline_by_clip.insert(id.clone(), timeline_id);
            }
        }
        pending.extend(&mut element.children);
    }
    if timeline_by_clip.is_empty() {
        return;
    }

    let mut pending = vec![root];
    while let Some(element) = pending.pop() {
        if let Some(reference) = element
            .attributes
            .get_mut("reference")
            .filter(|_| element.name == "Clip")
        {
            if let Some(timeline_id) = timeline_by_clip.get(reference) {
                reference.clone_from(timeline_id);
            }
        }
        pending.extend(&mut element.children);
    }
}

fn encode_device_xml(
    dev: &DeviceIr,
    used_ids: &mut HashSet<String>,
    seq_counter: &mut usize,
    zip_entries: &mut BTreeMap<String, Vec<u8>>,
    report: &mut LossReport,
) -> XmlElement {
    match dev {
        DeviceIr::Builtin(b) => {
            let tag = match b.dawproject_role.as_str() {
                "Equalizer" | "Gain" | "Utility" | "Compressor" | "Limiter" | "NoiseGate" => {
                    b.dawproject_role.as_str()
                }
                _ => match b.kind.as_str() {
                    "purloom.peq" => "Equalizer",
                    "purloom.gain" => "Gain",
                    "purloom.compressor" => "Compressor",
                    "purloom.limiter" => "Limiter",
                    "purloom.noisegate" => "NoiseGate",
                    _ => "Utility",
                },
            };
            let id = ensure_unique_id(&b.id, "dev", used_ids, seq_counter);
            let mut el = XmlElement::new(tag);
            el.attributes.insert("id".to_owned(), id);
            el.attributes
                .insert("deviceName".to_owned(), b.name.clone());
            el.attributes
                .insert("enabled".to_owned(), b.enabled.to_string());
            if !b.params.is_empty() {
                el.children.push(encode_params_xml(&b.params));
            }
            el
        }
        DeviceIr::MissingPlugin(mp) => {
            let id = ensure_unique_id(&mp.id, "plug", used_ids, seq_counter);
            let tag = mp.format.as_tag();
            let mut el = XmlElement::new(tag);
            el.attributes.insert("id".to_owned(), id.clone());
            el.attributes
                .insert("pluginID".to_owned(), mp.plugin_id.clone());
            el.attributes
                .insert("deviceName".to_owned(), mp.plugin_name.clone());
            el.attributes
                .insert("enabled".to_owned(), mp.enabled.to_string());
            if let Some(v) = &mp.vendor {
                el.attributes.insert("deviceVendor".to_owned(), v.clone());
            }
            if let Some(ver) = &mp.version {
                el.attributes
                    .insert("deviceVersion".to_owned(), ver.clone());
            }
            if !mp.opaque_state.is_empty() {
                let state_path = mp
                    .state_entry_path
                    .clone()
                    .unwrap_or_else(|| format!("plugins/{id}.state"));
                zip_entries.insert(state_path.clone(), mp.opaque_state.clone());
                let mut st_el = XmlElement::new("State");
                st_el.attributes.insert("path".to_owned(), state_path);
                el.children.push(st_el);
            }
            if !mp.param_bindings.is_empty() {
                el.children.push(encode_params_xml(&mp.param_bindings));
            }
            report.push(
                LossSeverity::Info,
                LossDomain::PluginState,
                format!("Device[{id}]"),
                format!(
                    "exported MissingPluginPlaceholder '{}' with preserved opaque state",
                    mp.plugin_name
                ),
                "roundtripped plugin XML node + state entry",
            );
            el
        }
    }
}

fn encode_params_xml(params: &[PluginParamBinding]) -> XmlElement {
    let mut params_el = XmlElement::new("Parameters");
    for p in params {
        let mut pel = XmlElement::new("RealParameter");
        pel.attributes.insert("id".to_owned(), p.id.clone());
        pel.attributes.insert("name".to_owned(), p.name.clone());
        if let Some(v) = p.value {
            pel.attributes.insert("value".to_owned(), format!("{v:.6}"));
        }
        if let Some(mn) = p.min {
            pel.attributes.insert("min".to_owned(), format!("{mn:.6}"));
        }
        if let Some(mx) = p.max {
            pel.attributes.insert("max".to_owned(), format!("{mx:.6}"));
        }
        if let Some(u) = &p.unit {
            pel.attributes.insert("unit".to_owned(), u.clone());
        }
        params_el.children.push(pel);
    }
    params_el
}

fn encode_clip_xml<'a>(
    clip: &'a ClipIr,
    asset_path_by_id: &HashMap<String, String>,
    emitted_link_sources: &mut HashMap<ClipLinkId, (String, &'a ClipIr)>,
    used_ids: &mut HashSet<String>,
    seq_counter: &mut usize,
    report: &mut LossReport,
) -> XmlElement {
    let id = ensure_unique_id(&clip.id, "clip", used_ids, seq_counter);
    let mut c_el = XmlElement::new("Clip");
    c_el.attributes.insert("id".to_owned(), id.clone());
    if clip.muted {
        c_el.attributes
            .insert("enable".to_owned(), "false".to_owned());
    }
    if let Some(name) = &clip.name {
        c_el.attributes.insert("name".to_owned(), name.clone());
    }
    c_el.attributes.insert(
        "time".to_owned(),
        format!("{:.6}", clip.start.to_beats_f64()),
    );
    c_el.attributes.insert(
        "duration".to_owned(),
        format!("{:.6}", clip.length.to_beats_f64()),
    );
    if let Some(ls) = clip.loop_start {
        c_el.attributes
            .insert("loopStart".to_owned(), format!("{:.6}", ls.to_beats_f64()));
    }
    if let Some(le) = clip.loop_end {
        c_el.attributes
            .insert("loopEnd".to_owned(), format!("{:.6}", le.to_beats_f64()));
    }

    if let Some(link) = clip.link_id {
        if let Some((source_id, source)) = emitted_link_sources.get(&link) {
            let can_reference = match (&clip.content, &source.content) {
                (ClipContent::Audio(audio), ClipContent::Audio(original)) => {
                    audio.gain_db == original.gain_db && clip.warp_markers == source.warp_markers
                }
                _ => true,
            };
            if can_reference {
                c_el.attributes
                    .insert("reference".to_owned(), source_id.clone());
                return c_el;
            }
            report.push(
                LossSeverity::Degraded,
                LossDomain::Asset,
                format!("Clip[{id}].Link"),
                format!(
                    "audio gain or warp markers differ from the linked source Clip[{source_id}]"
                ),
                "exported an independent clip to preserve its gain and warp markers",
            );
        } else {
            emitted_link_sources.insert(link, (id, clip));
        }
    }

    match &clip.content {
        ClipContent::Notes { notes, automation } => {
            let mut notes_el = XmlElement::new("Notes");
            for n in notes {
                let mut nel = XmlElement::new("Note");
                nel.attributes.insert("id".to_owned(), n.id.clone());
                nel.attributes
                    .insert("time".to_owned(), format!("{:.6}", n.start.to_beats_f64()));
                nel.attributes.insert(
                    "duration".to_owned(),
                    format!("{:.6}", n.length.to_beats_f64()),
                );
                nel.attributes.insert("key".to_owned(), n.key.to_string());
                nel.attributes.insert(
                    "vel".to_owned(),
                    format!("{:.6}", f64::from(n.velocity_u16) / f64::from(u16::MAX)),
                );
                nel.attributes.insert(
                    "rel".to_owned(),
                    format!(
                        "{:.6}",
                        f64::from(n.release_velocity_u16) / f64::from(u16::MAX)
                    ),
                );
                nel.attributes
                    .insert("channel".to_owned(), n.channel.to_string());
                if !n.expression_lanes.is_empty() {
                    let mut nl = XmlElement::new("Lanes");
                    for elane in &n.expression_lanes {
                        let expr_name = match elane.kind {
                            NoteExpressionKind::PerNotePitchBend => "pitchBend",
                            NoteExpressionKind::Timbre => "timbre",
                            NoteExpressionKind::PolyPressure => "pressure",
                            NoteExpressionKind::Gain => "gain",
                            NoteExpressionKind::Pan => "pan",
                            _ => continue,
                        };
                        let mut pel = XmlElement::new("Points");
                        let mut tel = XmlElement::new("Target");
                        tel.attributes
                            .insert("expression".to_owned(), expr_name.to_owned());
                        pel.children.push(tel);
                        for pt in &elane.points {
                            let mut rpt = XmlElement::new("RealPoint");
                            rpt.attributes.insert(
                                "time".to_owned(),
                                format!("{:.6}", pt.offset.to_beats_f64()),
                            );
                            rpt.attributes
                                .insert("value".to_owned(), format!("{:.6}", pt.normalized));
                            pel.children.push(rpt);
                        }
                        nl.children.push(pel);
                    }
                    nel.children.push(nl);
                }
                notes_el.children.push(nel);
            }
            c_el.children.push(notes_el);
            if !automation.is_empty() {
                let mut sub = XmlElement::new("Lanes");
                for l in automation {
                    sub.children
                        .push(encode_automation_lane_xml(l, used_ids, seq_counter));
                }
                c_el.children.push(sub);
            }
        }
        ClipContent::Audio(aud) => {
            let mut audio_el = XmlElement::new("Audio");
            if aud.gain_db != 0.0 {
                audio_el
                    .attributes
                    .insert("gain".to_owned(), aud.gain_db.to_string());
            }
            audio_el.attributes.insert(
                "duration".to_owned(),
                format!("{:.6}", aud.duration_seconds),
            );
            audio_el.attributes.insert(
                "sourceStart".to_owned(),
                format!("{:.6}", aud.source_offset_seconds),
            );
            if let Some(sr) = aud.sample_rate {
                audio_el
                    .attributes
                    .insert("sampleRate".to_owned(), sr.to_string());
            }
            if let Some(ch) = aud.channels {
                audio_el
                    .attributes
                    .insert("channels".to_owned(), ch.to_string());
            }
            let mut file_el = XmlElement::new("File");
            let path = asset_path_by_id
                .get(&aud.asset_id)
                .cloned()
                .unwrap_or_else(|| aud.asset_id.clone());
            file_el.attributes.insert("path".to_owned(), path);
            audio_el.children.push(file_el);

            if !clip.warp_markers.is_empty() {
                let mut warps_el = XmlElement::new("Warps");
                let tu = match clip.warp_markers[0].time_unit {
                    TimeUnit::Beats => "beats",
                    TimeUnit::Seconds => "seconds",
                };
                warps_el
                    .attributes
                    .insert("contentTimeUnit".to_owned(), tu.to_owned());
                warps_el.children.push(audio_el);
                for w in &clip.warp_markers {
                    let mut wel = XmlElement::new("Warp");
                    wel.attributes
                        .insert("time".to_owned(), format!("{:.6}", w.beat_time));
                    wel.attributes
                        .insert("contentTime".to_owned(), format!("{:.6}", w.source_time));
                    warps_el.children.push(wel);
                }
                c_el.children.push(warps_el);
            } else {
                c_el.children.push(audio_el);
            }
        }
        ClipContent::Container(children) => {
            let mut sub = XmlElement::new("Clips");
            for child in children {
                sub.children.push(encode_clip_xml(
                    child,
                    asset_path_by_id,
                    emitted_link_sources,
                    used_ids,
                    seq_counter,
                    report,
                ));
            }
            c_el.children.push(sub);
        }
        ClipContent::Empty => {}
    }

    c_el
}

fn encode_automation_lane_xml(
    lane: &AutomationLaneIr,
    used_ids: &mut HashSet<String>,
    seq_counter: &mut usize,
) -> XmlElement {
    let lid = ensure_unique_id(&lane.id, "lane", used_ids, seq_counter);
    let mut pts_el = XmlElement::new("Points");
    pts_el.attributes.insert("id".to_owned(), lid);
    if let Some(u) = &lane.unit {
        pts_el.attributes.insert("unit".to_owned(), u.clone());
    }
    if let Some(pid) = &lane.target.param_id {
        let mut tel = XmlElement::new("Target");
        tel.attributes.insert("parameter".to_owned(), pid.clone());
        pts_el.children.push(tel);
    }
    for pt in &lane.points {
        let mut rpt = XmlElement::new("RealPoint");
        rpt.attributes
            .insert("time".to_owned(), format!("{:.6}", pt.time.to_beats_f64()));
        rpt.attributes
            .insert("value".to_owned(), format!("{:.6}", pt.value));
        rpt.attributes.insert(
            "interpolation".to_owned(),
            match pt.shape {
                AutomationCurveShape::Hold => "hold".to_owned(),
                AutomationCurveShape::Linear => "linear".to_owned(),
            },
        );
        pts_el.children.push(rpt);
    }
    pts_el
}
