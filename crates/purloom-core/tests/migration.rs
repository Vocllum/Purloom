mod common;
#[path = "common/open.rs"]
mod open;

use open::open_from_string;
use purloom_core::{
    save_to_string, AssetId, ClipId, Error, InvariantViolation, Project, Tick, TrackId, MAX_TIME,
};
use serde_json::{json, Value};

const V0_GOLDEN: &str = include_str!("golden/v0_basic.purloom");
const V1_GOLDEN: &str = include_str!("golden/v1_basic.purloom");

fn v0_json() -> Value {
    serde_json::from_str(V0_GOLDEN).unwrap()
}

fn load_value(value: &Value) -> Result<Project, Error> {
    open_from_string(&serde_json::to_string(value).unwrap())
}

fn v0_with_clip(start: i64, length: i64) -> Value {
    let mut value = v0_json();
    value["assets"][0]["frames"] = json!(MAX_TIME);
    value["clips"][0]["start"] = json!(start);
    value["clips"][0]["src_offset"] = json!(0);
    value["clips"][0]["length"] = json!(length);
    value
}

#[test]
fn v0_golden_migrates_to_exactly_the_v1_golden_bytes() {
    let migrated = open_from_string(V0_GOLDEN).unwrap();
    assert_eq!(save_to_string(&migrated).as_bytes(), V1_GOLDEN.as_bytes());
    let reloaded = open_from_string(V1_GOLDEN).unwrap();
    assert_eq!(reloaded, migrated);
}

#[test]
fn v0_fields_map_to_the_documented_v1_values() {
    let project = open_from_string(V0_GOLDEN).unwrap();
    assert_eq!(project.preferred_sample_rate(), 48_000);
    assert_eq!(project.next_id(), 4);
    assert_eq!(project.loop_range(), None);
    assert_eq!(project.tempo_map().changes().count(), 1);
    assert_eq!(project.tempo_map().tempo_at(Tick(0)).milli_bpm(), 120_000);
    assert_eq!(project.meter_map().entries().len(), 1);
    assert_eq!(project.meter_map().meter_at(Tick(0)).numerator(), 4);
    assert_eq!(project.meter_map().meter_at(Tick(0)).denominator(), 4);
    let asset = &project.assets()[&AssetId(1)];
    assert_eq!(
        (
            asset.rel_path.as_str(),
            asset.channels,
            asset.sample_rate,
            asset.frames
        ),
        ("audio/basic.wav", 2, 48_000, 96_000)
    );
    let track = &project.tracks()[0];
    assert_eq!((track.id, track.name.as_str()), (TrackId(2), "Main"));
    assert_eq!(track.mix.gain, 1.0);
    assert_eq!(track.mix.pan, 0.0);
    assert!(!track.mix.mute && !track.mix.solo);
    assert!(track.devices.is_empty());
    let clip = &project.clips()[&ClipId(3)];
    assert_eq!((clip.track, clip.asset), (TrackId(2), AssetId(1)));
    assert_eq!(
        (clip.start, clip.source_offset, clip.source_frames),
        (Tick(960), 12_000, 48_000)
    );
    assert_eq!(project.clip_end(clip.id), Some(Tick(960 + 1_920)));
}

#[test]
fn v0_start_frames_floor_to_ticks_at_48khz_and_120_bpm() {
    for (frame, tick) in [
        (0_i64, 0_i64),
        (1, 0),
        (24, 0),
        (25, 1),
        (26, 1),
        (49, 1),
        (50, 2),
        (24_000, 960),
        (24_024, 960),
        (24_025, 961),
        (25 * (MAX_TIME - 1), MAX_TIME - 1),
        (25 * (MAX_TIME - 1) + 24, MAX_TIME - 1),
    ] {
        let project = load_value(&v0_with_clip(frame, 25)).unwrap();
        assert_eq!(
            project.clips()[&ClipId(3)].start,
            Tick(tick),
            "frame {frame}"
        );
    }
}

#[test]
fn v0_migration_loses_less_than_a_tick_at_the_start_and_never_shortens_the_clip() {
    for (frame, length) in [
        (0_i64, 1_i64),
        (24, 1),
        (24_001, 99),
        (12_345, 54_321),
        (7, 25),
    ] {
        let project = load_value(&v0_with_clip(frame, length)).unwrap();
        let clip = &project.clips()[&ClipId(3)];
        let end = project.clip_end(clip.id).unwrap();
        assert!(
            (0..25).contains(&(frame - clip.start.0 * 25)),
            "frame {frame}"
        );
        assert_eq!(end.0 - clip.start.0, (length + 24) / 25, "frame {frame}");
    }
}

#[test]
fn v0_migration_rejects_what_v1_validation_rejects() {
    for (start, length, expected) in [
        (-1_i64, 25_i64, InvariantViolation::ClipStart),
        (25 * MAX_TIME, 25, InvariantViolation::ClipEnd),
        (25 * MAX_TIME + 25, 25, InvariantViolation::ClipStart),
        (i64::MAX, 1, InvariantViolation::ClipStart),
        (0, 0, InvariantViolation::ClipLength),
    ] {
        assert!(
            matches!(
                load_value(&v0_with_clip(start, length)),
                Err(Error::InvariantViolation(found)) if found == expected
            ),
            "start {start}, length {length}"
        );
    }
    let mut value = v0_json();
    value["assets"][0]["frames"] = json!(MAX_TIME + 1);
    assert!(matches!(
        load_value(&value),
        Err(Error::InvariantViolation(InvariantViolation::AssetFrames))
    ));
}

#[test]
fn v0_sample_rate_must_be_48000() {
    for rate in [44_100, 96_000, 0] {
        let mut value = v0_json();
        value["sample_rate"] = json!(rate);
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(InvariantViolation::SampleRate))
        ));
    }
}

#[test]
fn v0_track_order_is_applied_and_must_be_contiguous() {
    let mut value = v0_json();
    value["next_id"] = json!(7);
    value["tracks"][0]["order"] = json!(1);
    value["tracks"] = json!([
        value["tracks"][0].clone(),
        { "id": 5, "name": "First in order", "order": 0 }
    ]);
    let project = load_value(&value).unwrap();
    let order: Vec<_> = project.tracks().iter().map(|track| track.id).collect();
    assert_eq!(order, [TrackId(5), TrackId(2)]);

    for invalid_order in [0_u64, 2, u64::MAX] {
        let mut value = v0_json();
        value["next_id"] = json!(5);
        value["tracks"].as_array_mut().unwrap().push(json!({
            "id": 4,
            "name": "Second",
            "order": invalid_order
        }));
        assert!(matches!(
            load_value(&value),
            Err(Error::InvariantViolation(InvariantViolation::TrackOrder))
        ));
    }
}

#[test]
fn v0_rejects_unknown_and_missing_fields() {
    let mut value = v0_json();
    value["extra"] = json!(1);
    assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    let mut value = v0_json();
    value["clips"][0]["extra"] = json!(1);
    assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    let mut value = v0_json();
    value["min_reader"] = json!(1);
    assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    for field in ["sample_rate", "next_id", "assets", "tracks", "clips"] {
        let mut value = v0_json();
        value.as_object_mut().unwrap().remove(field);
        assert!(matches!(load_value(&value), Err(Error::InvalidJson(_))));
    }
}

#[test]
fn migrating_twice_through_save_and_load_is_stable() {
    let first = save_to_string(&open_from_string(V0_GOLDEN).unwrap());
    let second = save_to_string(&open_from_string(&first).unwrap());
    assert_eq!(first, second);
}
