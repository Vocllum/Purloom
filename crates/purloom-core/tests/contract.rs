use std::collections::BTreeSet;
use std::fmt::Debug;
use std::hash::Hash;

use purloom_core::*;

fn derives<T: Clone + Debug + Eq + Ord + Hash>() {}

fn copies<T: Copy>() {}

#[test]
fn every_entry_point_has_its_contract_signature() {
    let _: fn(&mut History, &mut Project, Command) -> Result<ChangeSet> = History::do_changes;
    let _: fn(&mut History, &mut Project) -> Result<Option<ChangeSet>> = History::undo_changes;
    let _: fn(&mut History, &mut Project) -> Result<Option<ChangeSet>> = History::redo_changes;
    let _: fn(usize, usize) -> History = History::with_byte_budget;
    let _: fn(&History) -> usize = History::approx_bytes;
    let _: fn(&ChangeSet) -> bool = ChangeSet::is_empty;
    let _: fn(&mut ChangeSet, ChangeSet) = ChangeSet::merge;
    let _: fn(&Project) -> u64 = required_reader;
    let _: fn(&mut History, &mut Project, Command) -> Result<()> = History::do_;
    let _: fn(&mut History, &mut Project) -> Result<bool> = History::undo;
    let _: fn(&mut History, &mut Project) -> Result<bool> = History::redo;
    let _: fn(usize) -> History = History::with_limit;
    let _: fn() -> History = History::new;
    let _: fn(&mut Project, Command) -> Result<Applied> = Project::apply;
    let _: fn(&Project) -> Result<()> = validate_project;
    let _: fn(&Project) -> String = save_to_string;
}

#[test]
fn the_new_ids_addresses_and_change_set_have_the_contract_shapes() {
    macro_rules! all {
        ($check:ident: $($ty:ty),*) => { $($check::<$ty>();)* };
    }
    all!(copies: WireId, PanelId, PresetId, LaneId, NoteId);
    all!(derives: WireId, PanelId, PresetId, LaneId, NoteId, Addr, Target);
    let _: [u64; 5] = [
        WireId(1).0,
        PanelId(2).0,
        PresetId(3).0,
        LaneId(4).0,
        NoteId(5).0,
    ];
    let _ = ChangeSet {
        params: Vec::<(Target, f64)>::new(),
        lanes: BTreeSet::<LaneId>::new(),
        notes: BTreeSet::<ClipId>::new(),
        tracks: BTreeSet::<TrackId>::new(),
        global: false,
        transport: false,
        presentation: false,
        created: Vec::<u64>::new(),
    };
}
