#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_core::{Command, Project};

pub const MAX_TIME: i64 = 1 << 53;
const PPQ: i128 = 960;
const MAX_DEVICES_PER_TRACK: usize = 256;
const MAX_PARAMS_PER_DEVICE: usize = 1_024;

#[derive(Clone, Debug)]
struct Asset {
    id: u64,
    rel_path: String,
    content_hash: String,
    channels: u16,
    sample_rate: u32,
    frames: i64,
}

#[derive(Clone, Debug)]
struct Device {
    id: u64,
    kind: String,
    module_version: u32,
    enabled: bool,
    params: BTreeMap<String, f64>,
}

#[derive(Clone, Debug)]
struct Track {
    id: u64,
    name: String,
    gain: f32,
    pan: f32,
    mute: bool,
    solo: bool,
    devices: Vec<Device>,
}

#[derive(Clone, Debug)]
struct Clip {
    id: u64,
    track: u64,
    asset: u64,
    start: i64,
    source_offset: i64,
    source_frames: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub id: u64,
    pub track: u64,
    pub start: i64,
    pub end: i64,
}

pub fn visible(placements: &[Placement], track: u64, t0: i64, t1: i64) -> Vec<u64> {
    if t0 >= t1 {
        return Vec::new();
    }
    let mut ids: Vec<u64> = placements
        .iter()
        .filter(|placement| placement.track == track && placement.start < t1 && placement.end > t0)
        .map(|placement| placement.id)
        .collect();
    ids.sort_unstable();
    ids
}

#[derive(Clone, Debug)]
pub struct Model {
    preferred_sample_rate: u32,
    next_id: u64,
    tempo: Vec<(i64, u32)>,
    meter: Vec<(i64, u8, u8)>,
    assets: Vec<Asset>,
    tracks: Vec<Track>,
    clips: Vec<Clip>,
}

fn path_is_valid(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1_024
        && !path
            .chars()
            .any(|character| character < ' ' || "\\:\"*<>?|".contains(character))
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part.len() <= 255
                && !part.ends_with(['.', ' '])
                && !is_reserved_device(part)
        })
}

fn is_reserved_device(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_uppercase();
    let numbered = |prefix: &str, digits: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|rest| rest.chars().count() == 1 && digits.contains(rest))
    };
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered("COM", "0123456789\u{b9}\u{b2}\u{b3}")
        || numbered("LPT", "0123456789\u{b9}\u{b2}\u{b3}")
}

fn hash_is_valid(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Model {
    pub fn from_project(project: &Project) -> Self {
        Self {
            preferred_sample_rate: project.preferred_sample_rate(),
            next_id: project.next_id(),
            tempo: project
                .tempo_map()
                .changes()
                .map(|(tick, tempo)| (tick.0, tempo.milli_bpm()))
                .collect(),
            meter: project
                .meter_map()
                .entries()
                .iter()
                .map(|(tick, meter)| (tick.0, meter.numerator(), meter.denominator()))
                .collect(),
            assets: project
                .assets()
                .values()
                .map(|asset| Asset {
                    id: asset.id.0,
                    rel_path: asset.rel_path.clone(),
                    content_hash: asset.content_hash.clone(),
                    channels: asset.channels,
                    sample_rate: asset.sample_rate,
                    frames: asset.frames,
                })
                .collect(),
            tracks: project
                .tracks()
                .iter()
                .map(|track| Track {
                    id: track.id.0,
                    name: track.name.clone(),
                    gain: track.mix.gain,
                    pan: track.mix.pan,
                    mute: track.mix.mute,
                    solo: track.mix.solo,
                    devices: track
                        .devices
                        .iter()
                        .map(|device| Device {
                            id: device.id.0,
                            kind: device.kind.as_str().to_owned(),
                            module_version: device.module_version,
                            enabled: device.enabled,
                            params: device
                                .params
                                .iter()
                                .map(|(key, value)| (key.as_str().to_owned(), *value))
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
            clips: project
                .clips()
                .values()
                .map(|clip| Clip {
                    id: clip.id.0,
                    track: clip.track.0,
                    asset: clip.asset.0,
                    start: clip.start.0,
                    source_offset: clip.source_offset,
                    source_frames: clip.source_frames,
                })
                .collect(),
        }
    }

    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    pub fn set_next_id(&mut self, next_id: u64) {
        self.next_id = next_id;
    }

    pub fn apply(&self, command: &Command) -> Option<Self> {
        let mut staged = self.clone();
        staged.apply_in_place(command)?;
        Some(staged)
    }

    pub fn placements(&self) -> Vec<Placement> {
        let mut placements: Vec<_> = self
            .clips
            .iter()
            .map(|clip| Placement {
                id: clip.id,
                track: clip.track,
                start: clip.start,
                end: i64::try_from(self.clip_end(clip)).expect("ends stay within the time bound"),
            })
            .collect();
        placements.sort_unstable_by_key(|placement| placement.id);
        placements
    }

    fn alloc(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn track_index(&self, id: u64) -> Option<usize> {
        self.tracks.iter().position(|track| track.id == id)
    }

    fn clip_index(&self, id: u64) -> Option<usize> {
        self.clips.iter().position(|clip| clip.id == id)
    }

    fn device_index(&self, id: u64) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(track, entry)| {
            entry
                .devices
                .iter()
                .position(|device| device.id == id)
                .map(|device| (track, device))
        })
    }

    fn frame_at(&self, rate: u32, tick: i64) -> i128 {
        let mut frame = 0_i128;
        for (index, &(start, milli_bpm)) in self.tempo.iter().enumerate() {
            let reach = match self.tempo.get(index + 1) {
                Some(&(next, _)) if tick >= next => next,
                _ => tick,
            };
            frame += (i128::from(reach - start) * 60_000 * i128::from(rate))
                .div_euclid(i128::from(milli_bpm) * PPQ);
            if reach == tick {
                break;
            }
        }
        frame
    }

    fn ceil_tick(&self, rate: u32, frame: i128) -> i128 {
        let mut anchors = Vec::new();
        let mut anchor = 0_i128;
        for (index, &(start, milli_bpm)) in self.tempo.iter().enumerate() {
            if index > 0 {
                let (previous_start, previous_bpm) = self.tempo[index - 1];
                anchor += (i128::from(start - previous_start) * 60_000 * i128::from(rate))
                    .div_euclid(i128::from(previous_bpm) * PPQ);
            }
            anchors.push((start, anchor, milli_bpm));
        }
        let &(start, anchor, milli_bpm) = anchors
            .iter()
            .rev()
            .find(|(_, anchor, _)| *anchor <= frame)
            .unwrap_or(&anchors[0]);
        let numerator = (frame - anchor) * i128::from(milli_bpm) * PPQ;
        let denominator = 60_000 * i128::from(rate);
        let whole = numerator.div_euclid(denominator);
        let rounded_up = whole + i128::from(numerator.rem_euclid(denominator) != 0);
        i128::from(start) + rounded_up
    }

    fn end_tick(&self, rate: u32, start: i64, source_frames: i64) -> i128 {
        self.ceil_tick(rate, self.frame_at(rate, start) + i128::from(source_frames))
    }

    fn clip_end(&self, clip: &Clip) -> i128 {
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.id == clip.asset)
            .expect("clips reference existing assets");
        self.end_tick(asset.sample_rate, clip.start, clip.source_frames)
    }

    fn check_clip(
        &self,
        track: u64,
        asset: u64,
        start: i64,
        source_offset: i64,
        source_frames: i64,
    ) -> Option<()> {
        self.track_index(track)?;
        let asset = self.assets.iter().find(|entry| entry.id == asset)?;
        let valid = (0..=MAX_TIME).contains(&start)
            && source_frames > 0
            && source_offset >= 0
            && i128::from(source_offset) + i128::from(source_frames) <= i128::from(asset.frames)
            && self.end_tick(asset.sample_rate, start, source_frames) <= i128::from(MAX_TIME);
        valid.then_some(())
    }

    fn apply_in_place(&mut self, command: &Command) -> Option<()> {
        match command {
            Command::AddTrack { name } => {
                let id = self.alloc();
                self.tracks.push(Track {
                    id,
                    name: name.clone(),
                    gain: 1.0,
                    pan: 0.0,
                    mute: false,
                    solo: false,
                    devices: Vec::new(),
                });
            }
            Command::RemoveTrack { id } => {
                let index = self.track_index(id.0)?;
                if self.clips.iter().any(|clip| clip.track == id.0) {
                    return None;
                }
                self.tracks.remove(index);
            }
            Command::RenameTrack { id, name } => {
                let index = self.track_index(id.0)?;
                self.tracks[index].name = name.clone();
            }
            Command::MoveTrack { id, position } => {
                let from = self.track_index(id.0)?;
                if *position >= self.tracks.len() {
                    return None;
                }
                let track = self.tracks.remove(from);
                self.tracks.insert(*position, track);
            }
            Command::SetTrackMix { id, mix } => {
                let index = self.track_index(id.0)?;
                if !(0.0..=4.0).contains(&mix.gain) || !(-1.0..=1.0).contains(&mix.pan) {
                    return None;
                }
                let track = &mut self.tracks[index];
                track.gain = mix.gain + 0.0;
                track.pan = mix.pan + 0.0;
                track.mute = mix.mute;
                track.solo = mix.solo;
            }
            Command::AddAsset {
                rel_path,
                content_hash,
                channels,
                sample_rate,
                frames,
            } => {
                let valid = path_is_valid(rel_path)
                    && hash_is_valid(content_hash)
                    && (1..=128).contains(channels)
                    && (8_000..=192_000).contains(sample_rate)
                    && (0..=MAX_TIME).contains(frames);
                if !valid {
                    return None;
                }
                let key = rel_path.to_lowercase();
                if self
                    .assets
                    .iter()
                    .any(|asset| asset.rel_path.to_lowercase() == key)
                {
                    return None;
                }
                let id = self.alloc();
                self.assets.push(Asset {
                    id,
                    rel_path: rel_path.clone(),
                    content_hash: content_hash.to_ascii_lowercase(),
                    channels: *channels,
                    sample_rate: *sample_rate,
                    frames: *frames,
                });
            }
            Command::RemoveAsset { id } => {
                let index = self.assets.iter().position(|asset| asset.id == id.0)?;
                if self.clips.iter().any(|clip| clip.asset == id.0) {
                    return None;
                }
                self.assets.remove(index);
            }
            Command::AddClip {
                track,
                asset,
                start,
                source_offset,
                source_frames,
            } => {
                self.check_clip(track.0, asset.0, start.0, *source_offset, *source_frames)?;
                let id = self.alloc();
                self.clips.push(Clip {
                    id,
                    track: track.0,
                    asset: asset.0,
                    start: start.0,
                    source_offset: *source_offset,
                    source_frames: *source_frames,
                });
            }
            Command::RemoveClip { id } => {
                let index = self.clip_index(id.0)?;
                self.clips.remove(index);
            }
            Command::MoveClip { id, track, start } => {
                let index = self.clip_index(id.0)?;
                let clip = self.clips[index].clone();
                self.check_clip(
                    track.0,
                    clip.asset,
                    start.0,
                    clip.source_offset,
                    clip.source_frames,
                )?;
                self.clips[index].track = track.0;
                self.clips[index].start = start.0;
            }
            Command::TrimClip {
                id,
                start,
                source_offset,
                source_frames,
            } => {
                let index = self.clip_index(id.0)?;
                let clip = self.clips[index].clone();
                self.check_clip(
                    clip.track,
                    clip.asset,
                    start.0,
                    *source_offset,
                    *source_frames,
                )?;
                self.clips[index].start = start.0;
                self.clips[index].source_offset = *source_offset;
                self.clips[index].source_frames = *source_frames;
            }
            Command::SetTempoMap { tempo_map } => {
                self.tempo = tempo_map
                    .changes()
                    .map(|(tick, tempo)| (tick.0, tempo.milli_bpm()))
                    .collect();
                if self
                    .clips
                    .iter()
                    .any(|clip| self.clip_end(clip) > i128::from(MAX_TIME))
                {
                    return None;
                }
            }
            Command::SetMeterMap { meter_map } => {
                self.meter = meter_map
                    .entries()
                    .iter()
                    .map(|(tick, meter)| (tick.0, meter.numerator(), meter.denominator()))
                    .collect();
            }
            Command::AddDevice {
                track,
                position,
                kind,
                module_version,
                enabled,
                params,
            } => {
                let index = self.track_index(track.0)?;
                let length = self.tracks[index].devices.len();
                if length >= MAX_DEVICES_PER_TRACK || *position > length {
                    return None;
                }
                if params.len() > MAX_PARAMS_PER_DEVICE
                    || params.values().any(|value| !(0.0..=1.0).contains(value))
                {
                    return None;
                }
                let id = self.alloc();
                self.tracks[index].devices.insert(
                    *position,
                    Device {
                        id,
                        kind: kind.as_str().to_owned(),
                        module_version: *module_version,
                        enabled: *enabled,
                        params: params
                            .iter()
                            .map(|(key, value)| (key.as_str().to_owned(), *value + 0.0))
                            .collect(),
                    },
                );
            }
            Command::RemoveDevice { id } => {
                let (track, device) = self.device_index(id.0)?;
                self.tracks[track].devices.remove(device);
            }
            Command::MoveDevice {
                id,
                track,
                position,
            } => {
                let (from_track, from_device) = self.device_index(id.0)?;
                let to_track = self.track_index(track.0)?;
                let device = self.tracks[from_track].devices.remove(from_device);
                let target = &mut self.tracks[to_track].devices;
                if target.len() >= MAX_DEVICES_PER_TRACK || *position > target.len() {
                    return None;
                }
                target.insert(*position, device);
            }
            Command::SetDeviceEnabled { id, enabled } => {
                let (track, device) = self.device_index(id.0)?;
                self.tracks[track].devices[device].enabled = *enabled;
            }
            Command::SetDeviceParam { id, key, value } => {
                if !(0.0..=1.0).contains(value) {
                    return None;
                }
                let (track, device) = self.device_index(id.0)?;
                let params = &mut self.tracks[track].devices[device].params;
                if !params.contains_key(key.as_str()) && params.len() >= MAX_PARAMS_PER_DEVICE {
                    return None;
                }
                params.insert(key.as_str().to_owned(), *value + 0.0);
            }
            Command::Batch(commands) => {
                if commands.is_empty() {
                    return None;
                }
                for command in commands {
                    self.apply_in_place(command)?;
                }
            }
        }
        Some(())
    }

    pub fn render(&self) -> String {
        let mut assets: Vec<&Asset> = self.assets.iter().collect();
        assets.sort_by_key(|asset| asset.id);
        let mut clips: Vec<&Clip> = self.clips.iter().collect();
        clips.sort_by_key(|clip| clip.id);
        let root = object(vec![
            ("format", text("purloom-project")),
            ("version", raw(1)),
            ("min_reader", raw(1)),
            ("preferred_sample_rate", raw(self.preferred_sample_rate)),
            ("next_id", raw(self.next_id)),
            (
                "tempo_map",
                object(vec![
                    ("initial_milli_bpm", raw(self.tempo[0].1)),
                    (
                        "changes",
                        Json::List(
                            self.tempo[1..]
                                .iter()
                                .map(|(tick, milli_bpm)| {
                                    object(vec![
                                        ("tick", raw(*tick)),
                                        ("milli_bpm", raw(*milli_bpm)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ]),
            ),
            (
                "meter_map",
                Json::List(
                    self.meter
                        .iter()
                        .map(|(tick, numerator, denominator)| {
                            object(vec![
                                ("tick", raw(*tick)),
                                ("numerator", raw(*numerator)),
                                ("denominator", raw(*denominator)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "assets",
                Json::List(
                    assets
                        .iter()
                        .map(|asset| {
                            object(vec![
                                ("id", raw(asset.id)),
                                ("rel_path", text(&asset.rel_path)),
                                ("content_hash", text(&asset.content_hash)),
                                ("channels", raw(asset.channels)),
                                ("sample_rate", raw(asset.sample_rate)),
                                ("frames", raw(asset.frames)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "tracks",
                Json::List(self.tracks.iter().map(track_json).collect()),
            ),
            (
                "clips",
                Json::List(
                    clips
                        .iter()
                        .map(|clip| {
                            object(vec![
                                ("id", raw(clip.id)),
                                ("track", raw(clip.track)),
                                ("asset", raw(clip.asset)),
                                ("start", raw(clip.start)),
                                ("source_offset", raw(clip.source_offset)),
                                ("source_frames", raw(clip.source_frames)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]);
        let mut output = String::new();
        write_json(&root, 0, &mut output);
        output.push('\n');
        output
    }
}

enum Json {
    Raw(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

fn raw(value: impl ToString) -> Json {
    Json::Raw(value.to_string())
}

fn text(value: &str) -> Json {
    Json::Raw(serde_json::to_string(value).unwrap())
}

fn object(fields: Vec<(&str, Json)>) -> Json {
    Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn track_json(track: &Track) -> Json {
    object(vec![
        ("id", raw(track.id)),
        ("name", text(&track.name)),
        (
            "mix",
            object(vec![
                (
                    "gain",
                    Json::Raw(serde_json::to_string(&track.gain).unwrap()),
                ),
                ("pan", Json::Raw(serde_json::to_string(&track.pan).unwrap())),
                ("mute", raw(track.mute)),
                ("solo", raw(track.solo)),
            ]),
        ),
        (
            "devices",
            Json::List(
                track
                    .devices
                    .iter()
                    .map(|device| {
                        object(vec![
                            ("id", raw(device.id)),
                            ("kind", text(&device.kind)),
                            ("module_version", raw(device.module_version)),
                            ("enabled", raw(device.enabled)),
                            (
                                "params",
                                Json::Object(
                                    device
                                        .params
                                        .iter()
                                        .map(|(key, value)| {
                                            (
                                                key.clone(),
                                                Json::Raw(serde_json::to_string(value).unwrap()),
                                            )
                                        })
                                        .collect(),
                                ),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn write_json(json: &Json, depth: usize, output: &mut String) {
    let indent = |level: usize| "  ".repeat(level);
    match json {
        Json::Raw(value) => output.push_str(value),
        Json::List(items) if items.is_empty() => output.push_str("[]"),
        Json::List(items) => {
            output.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push_str(",\n");
                }
                output.push_str(&indent(depth + 1));
                write_json(item, depth + 1, output);
            }
            output.push('\n');
            output.push_str(&indent(depth));
            output.push(']');
        }
        Json::Object(fields) if fields.is_empty() => output.push_str("{}"),
        Json::Object(fields) => {
            output.push_str("{\n");
            for (index, (key, value)) in fields.iter().enumerate() {
                if index > 0 {
                    output.push_str(",\n");
                }
                output.push_str(&indent(depth + 1));
                output.push_str(&serde_json::to_string(key).unwrap());
                output.push_str(": ");
                write_json(value, depth + 1, output);
            }
            output.push('\n');
            output.push_str(&indent(depth));
            output.push('}');
        }
    }
}
