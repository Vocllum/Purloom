use std::collections::BTreeMap;

use purloom_core::Panel;
use purloom_ui::views::{MAX_COLUMNS, MAX_ROWS};

const VERSION: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cell {
    pub(super) x: u16,
    pub(super) y: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stored {
    Auto,
    Grid {
        columns: u16,
        cells: BTreeMap<String, Cell>,
    },
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goal {
    At(u16, u16),
    By(i8, i8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Newer,
    Full,
    Nothing,
}

pub(super) fn capacity(columns: u16) -> usize {
    usize::from(columns) * usize::from(MAX_ROWS)
}

pub(super) fn read(panel: &Panel) -> Stored {
    if panel.blob.is_null() {
        return Stored::Auto;
    }
    let Some(object) = panel.blob.as_object() else {
        return Stored::Unknown;
    };
    let Some(grid) = object.get("grid").filter(|grid| !grid.is_null()) else {
        return Stored::Auto;
    };
    let Some(grid) = grid.as_object() else {
        return Stored::Unknown;
    };
    if grid.get("v").and_then(|version| version.as_u64()) != Some(VERSION) {
        return Stored::Unknown;
    }
    let columns = grid
        .get("columns")
        .and_then(|columns| columns.as_u64())
        .and_then(|columns| u16::try_from(columns).ok())
        .filter(|columns| (1..=MAX_COLUMNS).contains(columns));
    let Some(columns) = columns else {
        return Stored::Unknown;
    };
    let mut cells = BTreeMap::new();
    if let Some(found) = grid.get("cells").and_then(|cells| cells.as_object()) {
        for (control, cell) in found {
            let part = |name: &str| {
                cell.get(name)
                    .and_then(|value| value.as_u64())
                    .and_then(|value| u16::try_from(value).ok())
            };
            if let (Some(x), Some(y)) = (part("x"), part("y")) {
                if x < columns && y < MAX_ROWS {
                    cells.insert(control.clone(), Cell { x, y });
                }
            }
        }
    }
    Stored::Grid { columns, cells }
}

pub(super) fn flow(count: usize, columns: u16) -> Option<Vec<Cell>> {
    let columns = columns.max(1);
    if count > capacity(columns) {
        return None;
    }
    let columns = usize::from(columns);
    Some(
        (0..count)
            .map(|index| Cell {
                x: (index % columns) as u16,
                y: (index / columns) as u16,
            })
            .collect(),
    )
}

fn first_free(taken: &[Cell], columns: u16) -> Option<Cell> {
    (0..MAX_ROWS)
        .flat_map(|y| (0..columns).map(move |x| Cell { x, y }))
        .find(|cell| !taken.contains(cell))
}

pub(super) fn resolve(
    cells: &BTreeMap<String, Cell>,
    columns: u16,
    controls: &[String],
) -> Option<Vec<Cell>> {
    if controls.len() > capacity(columns) {
        return None;
    }
    let mut placed: Vec<Option<Cell>> = Vec::with_capacity(controls.len());
    let mut taken: Vec<Cell> = Vec::new();
    for control in controls {
        let declared = cells
            .get(control)
            .copied()
            .filter(|cell| !taken.contains(cell));
        if let Some(cell) = declared {
            taken.push(cell);
        }
        placed.push(declared);
    }
    placed
        .into_iter()
        .map(|cell| match cell {
            Some(cell) => Some(cell),
            None => {
                let found = first_free(&taken, columns)?;
                taken.push(found);
                Some(found)
            }
        })
        .collect()
}

pub(super) fn store(
    panel: &mut Panel,
    columns: u16,
    cells: &[(String, Cell)],
    dropped: &[String],
) -> bool {
    if matches!(read(panel), Stored::Unknown) {
        return false;
    }
    let mut object = panel.blob.as_object().cloned().unwrap_or_default();
    let mut grid = object
        .get("grid")
        .and_then(|grid| grid.as_object())
        .cloned()
        .unwrap_or_default();
    let mut empty = grid.clone();
    empty.clear();
    let mut table = grid
        .get("cells")
        .and_then(|table| table.as_object())
        .cloned()
        .unwrap_or_else(|| empty.clone());
    for control in dropped {
        table.remove(control);
    }
    for (control, cell) in cells {
        let mut entry = table
            .get(control)
            .and_then(|entry| entry.as_object())
            .cloned()
            .unwrap_or_else(|| empty.clone());
        entry.insert("x".to_owned(), cell.x.into());
        entry.insert("y".to_owned(), cell.y.into());
        table.insert(control.clone(), entry.into());
    }
    grid.insert("v".to_owned(), VERSION.into());
    grid.insert("columns".to_owned(), columns.into());
    grid.insert("cells".to_owned(), table.into());
    object.insert("grid".to_owned(), grid.into());
    panel.blob = object.into();
    true
}

pub(super) fn controls(panel: &Panel) -> Vec<String> {
    panel
        .bindings
        .iter()
        .map(|binding| binding.control.clone())
        .collect()
}

pub(super) fn relocate(
    panel: &mut Panel,
    slot: usize,
    goal: Goal,
    requested: u16,
) -> Result<(), Refusal> {
    let controls = controls(panel);
    if slot >= controls.len() {
        return Err(Refusal::Nothing);
    }
    let (columns, mut cells) = match read(panel) {
        Stored::Unknown => return Err(Refusal::Newer),
        Stored::Grid { columns, cells } => (
            columns,
            resolve(&cells, columns, &controls).ok_or(Refusal::Full)?,
        ),
        Stored::Auto => {
            let columns = requested.clamp(1, MAX_COLUMNS);
            (columns, flow(controls.len(), columns).ok_or(Refusal::Full)?)
        }
    };
    let here = cells[slot];
    let wanted = match goal {
        Goal::At(x, y) => (i32::from(x), i32::from(y)),
        Goal::By(dx, dy) => (
            i32::from(here.x) + i32::from(dx),
            i32::from(here.y) + i32::from(dy),
        ),
    };
    let inside =
        (0..i32::from(columns)).contains(&wanted.0) && (0..i32::from(MAX_ROWS)).contains(&wanted.1);
    if !inside {
        return Err(Refusal::Nothing);
    }
    let target = Cell {
        x: wanted.0 as u16,
        y: wanted.1 as u16,
    };
    if target == here {
        return Err(Refusal::Nothing);
    }
    if let Some(other) = cells.iter().position(|cell| *cell == target) {
        cells[other] = here;
    }
    cells[slot] = target;
    let pairs: Vec<(String, Cell)> = controls.into_iter().zip(cells).collect();
    if store(panel, columns, &pairs, &[]) {
        Ok(())
    } else {
        Err(Refusal::Newer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_core::{Binding, PanelId, ParamKey};

    fn panel(blob: &str, controls: &[&str]) -> Panel {
        Panel {
            id: PanelId(1),
            name: "Synth".to_owned(),
            schema: 1,
            bindings: controls
                .iter()
                .map(|control| Binding {
                    control: (*control).to_owned(),
                    exposed: ParamKey::new(*control).unwrap(),
                })
                .collect(),
            blob: blob.parse().unwrap(),
        }
    }

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn many(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("c{index}")).collect()
    }

    fn bind(panel: &mut Panel, controls: &[String]) {
        panel.bindings = controls
            .iter()
            .map(|control| Binding {
                control: control.clone(),
                exposed: ParamKey::new(control.as_str()).unwrap(),
            })
            .collect();
    }

    #[test]
    fn a_schema_one_row_an_empty_blob_and_a_missing_grid_all_stay_automatic() {
        for blob in [r#"{"layout":"row"}"#, "null", "{}", r#"{"grid":null}"#] {
            assert_eq!(read(&panel(blob, &["a"])), Stored::Auto, "{blob}");
        }
    }

    #[test]
    fn unknown_shapes_are_not_edited_and_are_kept_byte_for_byte() {
        for blob in [
            r#"{"grid":{"v":2,"columns":4,"cells":{}}}"#,
            r#"{"grid":{"v":1,"columns":0,"cells":{}}}"#,
            r#"{"grid":{"v":1,"columns":99,"cells":{}}}"#,
            r#"{"grid":[1,2]}"#,
            "[1,2,3]",
            "\"layout\"",
        ] {
            let mut subject = panel(blob, &["a"]);
            let before = subject.blob.clone();
            assert_eq!(read(&subject), Stored::Unknown, "{blob}");
            let cells = [("a".to_owned(), Cell { x: 0, y: 0 })];
            assert!(!store(&mut subject, 4, &cells, &[]));
            assert_eq!(
                relocate(&mut subject, 0, Goal::At(1, 0), 4),
                Err(Refusal::Newer)
            );
            assert_eq!(subject.blob, before, "{blob}");
        }
    }

    #[test]
    fn a_store_keeps_every_unknown_key_at_the_blob_grid_and_cell_level() {
        let mut subject = panel(
            r#"{"layout":"row","future":{"deep":[1,2,{"k":true}]},"grid":{"v":1,"columns":6,"spacing":3,"cells":{"a":{"x":0,"y":0,"size":"wide","tags":[1,2]},"ghost":{"x":5,"y":5,"note":"kept"}}}}"#,
            &["a", "b"],
        );
        let cells = [
            ("a".to_owned(), Cell { x: 2, y: 1 }),
            ("b".to_owned(), Cell { x: 0, y: 0 }),
        ];
        assert!(store(&mut subject, 6, &cells, &[]));
        let Stored::Grid {
            columns,
            cells: read_back,
        } = read(&subject)
        else {
            panic!("not a grid");
        };
        assert_eq!(columns, 6);
        assert_eq!(read_back["a"], Cell { x: 2, y: 1 });
        assert_eq!(read_back["b"], Cell { x: 0, y: 0 });
        let expected = panel(
            r#"{"layout":"row","future":{"deep":[1,2,{"k":true}]},"grid":{"v":1,"columns":6,"spacing":3,"cells":{"a":{"x":2,"y":1,"size":"wide","tags":[1,2]},"b":{"x":0,"y":0},"ghost":{"x":5,"y":5,"note":"kept"}}}}"#,
            &["a", "b"],
        );
        assert_eq!(subject.blob, expected.blob);
    }

    #[test]
    fn a_dropped_control_loses_only_its_own_cell() {
        let mut subject = panel(
            r#"{"grid":{"v":1,"columns":4,"cells":{"a":{"x":0,"y":0,"k":1},"b":{"x":1,"y":0,"k":2}}}}"#,
            &["a"],
        );
        let cells = [("a".to_owned(), Cell { x: 3, y: 2 })];
        assert!(store(&mut subject, 4, &cells, &["b".to_owned()]));
        let expected = panel(
            r#"{"grid":{"v":1,"columns":4,"cells":{"a":{"x":3,"y":2,"k":1}}}}"#,
            &["a"],
        );
        assert_eq!(subject.blob, expected.blob);
    }

    #[test]
    fn a_null_blob_becomes_an_object_with_only_the_grid() {
        let mut subject = panel("null", &["a"]);
        let cells = [("a".to_owned(), Cell { x: 1, y: 1 })];
        assert!(store(&mut subject, 5, &cells, &[]));
        let expected = panel(
            r#"{"grid":{"v":1,"columns":5,"cells":{"a":{"x":1,"y":1}}}}"#,
            &["a"],
        );
        assert_eq!(subject.blob, expected.blob);
    }

    #[test]
    fn resolving_places_declared_cells_and_flows_the_rest_into_free_ones() {
        let mut declared = BTreeMap::new();
        declared.insert("b".to_owned(), Cell { x: 0, y: 0 });
        declared.insert("c".to_owned(), Cell { x: 0, y: 0 });
        let cells = resolve(&declared, 3, &ids(&["a", "b", "c", "d"])).unwrap();
        assert_eq!(cells[1], Cell { x: 0, y: 0 });
        assert_eq!(cells[0], Cell { x: 1, y: 0 });
        assert_eq!(cells[2], Cell { x: 2, y: 0 });
        assert_eq!(cells[3], Cell { x: 0, y: 1 });
        let distinct: std::collections::BTreeSet<_> =
            cells.iter().map(|cell| (cell.x, cell.y)).collect();
        assert_eq!(distinct.len(), 4);
    }

    #[test]
    fn a_panel_with_more_controls_than_the_grid_holds_is_never_squeezed_into_it() {
        let columns = 2;
        let full = many(capacity(columns));
        let cells = resolve(&BTreeMap::new(), columns, &full).unwrap();
        let distinct: std::collections::BTreeSet<_> =
            cells.iter().map(|cell| (cell.x, cell.y)).collect();
        assert_eq!(distinct.len(), full.len());
        assert!(resolve(&BTreeMap::new(), columns, &many(capacity(columns) + 1)).is_none());
        assert!(flow(capacity(columns) + 1, columns).is_none());
        assert_eq!(
            flow(capacity(columns), columns).unwrap().len(),
            capacity(columns)
        );

        let mut legal = panel(r#"{"layout":"row"}"#, &[]);
        bind(&mut legal, &many(capacity(MAX_COLUMNS) + 1));
        let before = legal.blob.clone();
        assert_eq!(
            relocate(&mut legal, 0, Goal::At(1, 0), MAX_COLUMNS),
            Err(Refusal::Full)
        );
        assert_eq!(legal.blob, before);
    }

    #[test]
    fn a_grid_that_cannot_hold_the_panel_refuses_the_move_and_keeps_the_blob() {
        let mut subject = panel(
            r#"{"grid":{"v":1,"columns":1,"cells":{"c0":{"x":0,"y":0}}}}"#,
            &[],
        );
        bind(&mut subject, &many(usize::from(MAX_ROWS) + 3));
        let before = subject.blob.clone();
        assert_eq!(
            relocate(&mut subject, 1, Goal::By(0, -1), 1),
            Err(Refusal::Full)
        );
        assert_eq!(subject.blob, before);
    }

    #[test]
    fn a_move_swaps_with_an_occupant_and_never_leaves_the_grid() {
        let mut subject = panel("null", &["a", "b", "c"]);
        assert_eq!(relocate(&mut subject, 0, Goal::At(1, 0), 4), Ok(()));
        let Stored::Grid { columns, cells } = read(&subject) else {
            panic!("not a grid");
        };
        assert_eq!(columns, 4);
        assert_eq!(cells["a"], Cell { x: 1, y: 0 });
        assert_eq!(cells["b"], Cell { x: 0, y: 0 });
        assert_eq!(cells["c"], Cell { x: 2, y: 0 });
        assert_eq!(
            relocate(&mut subject, 0, Goal::By(-5, 0), 4),
            Err(Refusal::Nothing)
        );
        assert_eq!(
            relocate(&mut subject, 2, Goal::By(0, -1), 4),
            Err(Refusal::Nothing)
        );
        assert_eq!(
            relocate(&mut subject, 2, Goal::At(4, 0), 4),
            Err(Refusal::Nothing)
        );
        assert_eq!(
            relocate(&mut subject, 2, Goal::At(2, 0), 4),
            Err(Refusal::Nothing)
        );
    }

    #[test]
    fn out_of_range_cells_are_dropped_on_read() {
        let found = read(&panel(
            r#"{"grid":{"v":1,"columns":3,"cells":{"a":{"x":3,"y":0},"b":{"x":1,"y":99},"c":{"x":2,"y":2},"d":{"x":-1,"y":0}}}}"#,
            &["a", "b", "c", "d"],
        ));
        let Stored::Grid { cells, .. } = found else {
            panic!("not a grid");
        };
        assert_eq!(cells.len(), 1);
        assert_eq!(cells["c"], Cell { x: 2, y: 2 });
    }

    #[test]
    fn the_flow_is_row_major() {
        let cells = flow(5, 2).unwrap();
        assert_eq!(
            cells,
            [
                Cell { x: 0, y: 0 },
                Cell { x: 1, y: 0 },
                Cell { x: 0, y: 1 },
                Cell { x: 1, y: 1 },
                Cell { x: 0, y: 2 },
            ]
        );
    }
}
