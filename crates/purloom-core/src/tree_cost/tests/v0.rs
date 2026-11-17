use serde_json::{json, Value};

use super::{payload, peak_during, MIB};
use crate::limits::MAX_TREE_ESTIMATE_BYTES;
use crate::migrate::v0_to_v1;
use crate::tree_cost::{check_migration, estimate};
use crate::{load_from_str, Error, InvariantViolation, MAX_ASSETS, MAX_CLIPS};

fn version_0_tracks(count: usize) -> String {
    let tracks: Vec<String> = (0..count)
        .map(|index| format!("{{\"id\":{},\"name\":\"t\",\"order\":{index}}}", index + 2))
        .collect();
    format!(
        "{{\"format\":\"purloom-project\",\"version\":0,\"sample_rate\":48000,\"next_id\":{},\"assets\":[],\"tracks\":[{}],\"clips\":[]}}",
        count + 10,
        tracks.join(",")
    )
}

#[test]
fn a_version_0_file_over_the_track_cap_is_refused_before_its_migrated_tree_is_built() {
    let text = version_0_tracks(20_000);
    let estimated = estimate(&text);
    let (peak, result) = peak_during(|| load_from_str(&text));
    assert!(
        matches!(
            result,
            Err(Error::InvariantViolation(InvariantViolation::TrackCount))
        ),
        "{result:?}"
    );
    assert!(
        peak * 100 <= estimated * 120,
        "peak {peak} over 1.2 x estimate {estimated}"
    );
}

fn version_0_with(assets: usize, clips: usize) -> Value {
    let mut file = json!({
        "format": "purloom-project", "version": 0, "sample_rate": 48_000, "next_id": 10, "tracks": []
    });
    file["assets"] = Value::Array(vec![json!([1, "", "", 2, 3]); assets]);
    file["clips"] = Value::Array(vec![json!([3, 2, 1, 0, 0, 1]); clips]);
    file
}

#[test]
fn a_version_0_file_over_the_asset_or_clip_cap_is_refused_before_its_migrated_tree_is_built() {
    for (assets, clips, violation) in [
        (MAX_ASSETS + 1, 0, InvariantViolation::AssetCount),
        (0, MAX_CLIPS + 1, InvariantViolation::ClipCount),
    ] {
        let refused = matches!(
            v0_to_v1(version_0_with(assets, clips)),
            Err(Error::InvariantViolation(found)) if found == violation
        );
        assert!(refused, "{violation:?}");
    }
}

fn version_0_array_clips(count: usize) -> String {
    format!(
        "{{\"format\":\"purloom-project\",\"version\":0,\"sample_rate\":48000,\"next_id\":{},\"assets\":[],\"tracks\":[],\"clips\":[{}]}}",
        count + 10,
        vec!["[3,2,1,0,0,1]"; count].join(",")
    )
}

#[test]
fn a_version_0_file_whose_migrated_tree_would_pass_the_limit_is_refused_before_it_is_built() {
    let text = version_0_array_clips(MAX_CLIPS);
    assert!(estimate(&text) <= MAX_TREE_ESTIMATE_BYTES);
    let (peak, result) = peak_during(|| load_from_str(&text));
    assert!(
        matches!(
            result,
            Err(Error::Migration {
                from: 0,
                reason: "the file tree would be too large"
            })
        ),
        "{result:?}"
    );
    assert!(peak < MAX_TREE_ESTIMATE_BYTES, "peak {peak}");
}

#[test]
fn the_migration_check_names_its_source_version_and_the_limit_reason() {
    let nested = payload("{\"\":{\"\":0}}", 12 * MIB);
    assert!(matches!(
        check_migration(&nested, 7),
        Err(Error::Migration {
            from: 7,
            reason: "the file tree would be too large"
        })
    ));
    assert!(check_migration("[1]", 7).is_ok());
}
