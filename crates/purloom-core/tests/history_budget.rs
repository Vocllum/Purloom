use purloom_core::{
    Command, History, ModuleKind, ParamKey, Project, TrackId, DEFAULT_HISTORY_BYTES,
};

fn track(name: &str) -> Command {
    Command::AddTrack { name: name.into() }
}

fn one_entry() -> usize {
    let mut history = History::new();
    history.do_(&mut Project::new(), track("A")).unwrap();
    history.approx_bytes()
}

fn fill(history: &mut History, project: &mut Project, names: &[&str]) {
    for name in names {
        history.do_(project, track(name)).unwrap();
    }
}

fn undoable(history: &mut History, project: &mut Project) -> usize {
    std::iter::from_fn(|| history.undo(project).unwrap().then_some(())).count()
}

#[test]
fn the_budget_and_the_entry_limit_evict_the_oldest_and_never_the_newest() {
    let s = one_entry();
    #[rustfmt::skip]
    let cases = [
        (1_000, 4 * s, 4), (1_000, 3 * s, 3), (1_000, 3 * s - 1, 2), (1_000, 0, 1),
        (2, 5 * s, 2), (5, 2 * s, 2), (0, 9 * s, 0),
    ];
    for (entries, bytes, kept) in cases {
        let (mut project, mut history) =
            (Project::new(), History::with_byte_budget(entries, bytes));
        fill(&mut history, &mut project, &["A", "B", "C", "D", "E", "F"]);
        assert_eq!(
            (history.undo_len(), history.approx_bytes()),
            (kept, kept * s),
            "{entries} {bytes}"
        );
        assert_eq!(undoable(&mut history, &mut project), kept);
        assert_eq!(
            (history.approx_bytes(), project.tracks().len()),
            (0, 6 - kept)
        );
        while history.redo(&mut project).unwrap() {}
        assert_eq!(history.approx_bytes(), kept * s);
    }
}

#[test]
fn the_save_point_rules_hold_for_eviction_by_bytes() {
    let s = one_entry();
    let (mut project, mut history) = (Project::new(), History::with_byte_budget(100, s));
    history.mark_saved();
    fill(&mut history, &mut project, &["A", "B"]);
    undoable(&mut history, &mut project);
    assert!(history.is_dirty());
    let (mut project, mut history) = (Project::new(), History::with_byte_budget(100, 2 * s));
    fill(&mut history, &mut project, &["A"]);
    history.mark_saved();
    fill(&mut history, &mut project, &["B", "C"]);
    assert_eq!(undoable(&mut history, &mut project), 2);
    assert!(!history.is_dirty());
}

#[test]
fn a_bulk_batch_bigger_than_the_budget_is_applied_once_and_evicted_by_the_next_edit() {
    let s = one_entry();
    let bulk = |n: usize| Command::Batch((0..n).map(|n| track(&format!("T{n:02}"))).collect());
    let sizes = [1, 2, 50].map(|n| {
        let mut history = History::new();
        history.do_(&mut Project::new(), bulk(n)).unwrap();
        history.approx_bytes()
    });
    assert_eq!(sizes[2] - sizes[0], 49 * (sizes[1] - sizes[0]));
    let (mut project, mut history) = (Project::new(), History::with_byte_budget(100, 2 * s));
    history.do_(&mut project, bulk(50)).unwrap();
    assert_eq!((project.tracks().len(), history.undo_len()), (50, 1));
    assert_eq!(history.approx_bytes(), sizes[2]);
    assert!(history.undo(&mut project).unwrap() && project.tracks().is_empty());
    assert!(history.redo(&mut project).unwrap() && project.tracks().len() == 50);
    history.do_(&mut project, track("Z")).unwrap();
    assert_eq!((history.undo_len(), history.approx_bytes()), (1, s));
    assert_eq!(undoable(&mut history, &mut project), 1);
    assert_eq!(project.tracks().len(), 50);
    history.do_(&mut project, bulk(50)).unwrap();
    history.do_(&mut project, bulk(50)).unwrap();
    assert_eq!(history.undo_len(), 1);
}

#[test]
fn a_group_counts_while_open_and_once_closed_and_is_never_evicted_for_its_size() {
    let s = one_entry();
    let group = |history: &mut History, project: &mut Project| {
        let empty = history.approx_bytes();
        history.begin_group().unwrap();
        assert_eq!(history.approx_bytes(), empty);
        fill(history, project, &["C", "D", "E"]);
        let open = history.approx_bytes();
        history.end_group().unwrap();
        open
    };
    let mut measured = History::new();
    group(&mut measured, &mut Project::new());
    let g = measured.approx_bytes();
    #[rustfmt::skip]
    let cases = [(usize::MAX, 2 * s + g, 3, 2 * s + g), (g + s / 2, 2 * s + g, 1, g), (g / 2, s + g, 1, g)];
    for (budget, open, kept, bytes) in cases {
        let (mut project, mut history) = (Project::new(), History::with_byte_budget(100, budget));
        fill(&mut history, &mut project, &["A", "B"]);
        assert_eq!(group(&mut history, &mut project), open, "{budget}");
        let closed = (history.undo_len(), history.approx_bytes());
        assert_eq!(closed, (kept, bytes), "{budget}");
        assert_eq!(undoable(&mut history, &mut project), kept);
    }
}

fn filter_with_many_params(track: u64) -> Command {
    let key = |n| ParamKey::new(format!("{n:0>100}")).unwrap();
    Command::AddDevice {
        track: TrackId(track),
        position: 0,
        kind: ModuleKind::new("filter").unwrap(),
        module_version: 1,
        enabled: true,
        params: (0..1_024).map(|n| (key(n), 0.5)).collect(),
    }
}

#[test]
fn new_and_default_enforce_the_default_byte_budget_while_explicit_budget_can_be_unbounded() {
    for mut history in [History::new(), History::default()] {
        let mut project = Project::new();
        for id in [1, 242] {
            project.apply(track("T")).unwrap();
            let add = filter_with_many_params(id);
            (0..240).for_each(|_| drop(project.apply(add.clone()).unwrap()));
            let remove = Command::RemoveTrack { id: TrackId(id) };
            history.do_(&mut project, remove).unwrap();
        }
        assert!(history.approx_bytes() <= DEFAULT_HISTORY_BYTES);
        assert_eq!(history.undo_len(), 1);
    }

    let (mut project, mut unbounded) =
        (Project::new(), History::with_byte_budget(1_000, usize::MAX));
    for id in [1, 242] {
        project.apply(track("T")).unwrap();
        let add = filter_with_many_params(id);
        (0..240).for_each(|_| drop(project.apply(add.clone()).unwrap()));
        let remove = Command::RemoveTrack { id: TrackId(id) };
        unbounded.do_(&mut project, remove).unwrap();
    }
    assert!(unbounded.approx_bytes() > DEFAULT_HISTORY_BYTES);
    assert_eq!(unbounded.undo_len(), 2);
}
