mod common;

use std::fs;

use common::TestDirectory;
use purloom_core::{
    open_project, save_to_string, Command, Error, History, InvariantViolation, Project, Tempo,
    TempoMap, Tick,
};
use serde_json::{json, Value};

const V1_BASIC: &str = include_str!("golden/v1_basic.purloom");

fn changes(count: usize) -> Vec<(Tick, Tempo)> {
    (1..=count as i64)
        .map(|tick| {
            let milli = 100_000 + 20_000 * (tick % 2) as u32;
            (Tick(tick), Tempo::from_milli_bpm(milli).unwrap())
        })
        .collect()
}

fn rates(count: usize) -> Vec<u32> {
    (0..count as u32).map(|index| 8_000 + index).collect()
}

fn file(tempo_changes: usize, asset_rates: &[u32]) -> Vec<u8> {
    let mut value: Value = serde_json::from_str(V1_BASIC).unwrap();
    let track = asset_rates.len() as u64 + 1;
    value["tempo_map"]["changes"] = (1..=tempo_changes as i64)
        .map(|tick| json!({ "tick": tick, "milli_bpm": 100_000 + tick % 7 }))
        .collect();
    value["assets"] = (0..asset_rates.len())
        .map(|index| {
            json!({
                "id": index + 1,
                "rel_path": format!("audio/a{index}.wav"),
                "content_hash": format!("{index:064x}"),
                "channels": 1,
                "sample_rate": asset_rates[index],
                "frames": 1000,
            })
        })
        .collect();
    value["tracks"][0]["id"] = json!(track);
    value["clips"] = (0..asset_rates.len() as u64)
        .map(|index| {
            let clip = track + 1 + index;
            json!({
                "id": clip,
                "track": track,
                "asset": index + 1,
                "start": 0,
                "source_offset": 0,
                "source_frames": 1000,
            })
        })
        .collect();
    value["next_id"] = json!(2 * track);
    serde_json::to_vec(&value).unwrap()
}

fn open(bytes: &[u8]) -> Result<Project, Error> {
    let directory = TestDirectory::new();
    let path = directory.path().join("project.purloom");
    fs::write(&path, bytes).unwrap();
    open_project(&path).map(|opened| opened.project)
}

fn refused(bytes: &[u8]) -> Error {
    match open(bytes) {
        Err(error) => error,
        Ok(_) => panic!("the file must be refused"),
    }
}

fn is(error: &Error, expected: InvariantViolation) -> bool {
    matches!(error, Error::InvariantViolation(found) if *found == expected)
}

fn add_asset(
    history: &mut History,
    project: &mut Project,
    index: usize,
    rate: u32,
) -> Result<(), Error> {
    let command = Command::AddAsset {
        rel_path: format!("audio/a{index}.wav"),
        content_hash: format!("{index:064x}"),
        channels: 1,
        sample_rate: rate,
        frames: 1000,
    };
    history.do_(project, command).map(drop)
}

#[test]
fn a_tempo_map_takes_8192_changes_and_refuses_8193_saying_what_the_limit_is() {
    assert!(TempoMap::new(Tempo::DEFAULT, &changes(8_192)).is_ok());
    let Err(error) = TempoMap::new(Tempo::DEFAULT, &changes(8_193)) else {
        panic!("8193 changes must be refused");
    };
    assert!(is(&error, InvariantViolation::TempoChangeCount), "{error}");
    assert!(error.to_string().contains("8192"), "{error}");
}

#[test]
fn the_largest_tempo_map_goes_through_the_command_undo_save_and_load() {
    let (mut project, mut history) = (Project::new(), History::new());
    let largest = TempoMap::new(Tempo::DEFAULT, &changes(8_192)).unwrap();
    let command = Command::SetTempoMap {
        tempo_map: largest.clone(),
    };
    history.do_(&mut project, command).unwrap();
    assert_eq!(project.tempo_map(), &largest);
    assert!(open(save_to_string(&project).as_bytes()).unwrap() == project);
    history.undo(&mut project).unwrap();
    assert_eq!(project.tempo_map(), &TempoMap::default());
    history.redo(&mut project).unwrap();
    assert_eq!(project.tempo_map(), &largest);
}

#[test]
fn a_file_takes_8192_tempo_changes_and_refuses_8193_and_the_audits_100000() {
    assert!(open(&file(8_192, &[48_000])).is_ok());
    let audit = file(100_000, &[48_000]);
    assert!(audit.len() > 3_000_000);
    for (count, bytes) in [(8_193, file(8_193, &[48_000])), (100_000, audit)] {
        let error = refused(&bytes);
        assert!(
            is(&error, InvariantViolation::TempoChangeCount),
            "{count}: {error}"
        );
        assert!(error.to_string().contains("8192"), "{error}");
    }
}

#[test]
fn a_project_takes_64_distinct_asset_rates_and_refuses_the_65th_until_one_is_gone() {
    let (mut project, mut history) = (Project::new(), History::new());
    for (index, rate) in rates(64).into_iter().enumerate() {
        assert!(
            add_asset(&mut history, &mut project, index, rate).is_ok(),
            "{rate}"
        );
    }
    assert!(add_asset(&mut history, &mut project, 64, 8_000).is_ok());
    let Err(error) = add_asset(&mut history, &mut project, 65, 9_000) else {
        panic!("the 65th rate must be refused");
    };
    assert!(is(&error, InvariantViolation::AssetRateCount), "{error}");
    assert!(error.to_string().contains("64"), "{error}");
    let sole = *project.assets().keys().nth(63).unwrap();
    history
        .do_(&mut project, Command::RemoveAsset { id: sole })
        .unwrap();
    assert!(add_asset(&mut history, &mut project, 66, 9_000).is_ok());
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert!(add_asset(&mut history, &mut project, 67, 9_000).is_err());
}

#[test]
fn a_file_takes_64_distinct_asset_rates_and_refuses_65_and_the_audits_1000() {
    assert!(open(&file(2, &rates(64))).is_ok());
    for count in [65, 1_000] {
        let error = refused(&file(2, &rates(count)));
        assert!(
            is(&error, InvariantViolation::AssetRateCount),
            "{count}: {error}"
        );
    }
}
