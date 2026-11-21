use crate::suite::{Suite, Wire};
use crate::{Device, DeviceId, Error, InvariantViolation, NodePosition, Result};

pub(crate) type Removed = (usize, Device, Option<NodePosition>, Vec<(usize, Wire)>);

fn touches(wire: &Wire, id: DeviceId) -> bool {
    wire.from.node == Some(id) || wire.to.node == Some(id)
}

pub(crate) fn swap_slot<T>(
    items: &mut Vec<T>,
    is: impl Fn(&T) -> bool,
    index: usize,
    item: Option<T>,
    wrong: Error,
    missing: Error,
) -> Result<Option<(usize, T)>> {
    let at = items.iter().position(&is);
    let room = items.len() - usize::from(at.is_some());
    match (item, at) {
        (Some(item), _) if is(&item) && index <= room => {
            let old = at.map(|at| (at, items.remove(at)));
            items.insert(index, item);
            Ok(old)
        }
        (Some(_), _) => Err(wrong),
        (None, Some(at)) => Ok(Some((at, items.remove(at)))),
        (None, None) => Err(missing),
    }
}

pub(crate) fn put_back<T>(items: &mut Vec<T>, is: impl Fn(&T) -> bool, old: Option<(usize, T)>) {
    if let Some(at) = items.iter().position(is) {
        items.remove(at);
    }
    if let Some((at, item)) = old {
        items.insert(at.min(items.len()), item);
    }
}

pub(crate) fn swap_node(
    suite: &mut Suite,
    id: DeviceId,
    index: usize,
    node: Option<Device>,
    position: Option<NodePosition>,
    wires: Vec<(usize, Wire)>,
) -> Result<Option<Removed>> {
    let at = suite.nodes.iter().position(|known| known.id == id);
    match (at, node) {
        (None, None) => Err(Error::MissingDevice(id)),
        (Some(_), Some(_)) => Err(Error::DuplicateId { id: id.0 }),
        (Some(at), None) => {
            let node = suite.nodes.remove(at);
            let position = suite.node_positions.remove(&id);
            let mut taken = Vec::new();
            let mut wire_index = 0;
            suite.wires.retain(|wire| {
                let hit = touches(wire, id);
                if hit {
                    taken.push((wire_index, wire.clone()));
                }
                wire_index += 1;
                !hit
            });
            Ok(Some((at, node, position, taken)))
        }
        (None, Some(node)) => {
            let room = suite.wires.len();
            let wires_fit = wires
                .iter()
                .enumerate()
                .all(|(count, (at, wire))| touches(wire, id) && *at <= room + count);
            if index > suite.nodes.len() || node.id != id || !wires_fit {
                return Err(Error::InvariantViolation(
                    InvariantViolation::DevicePosition,
                ));
            }
            suite.nodes.insert(index, node);
            if let Some(position) = position {
                suite.node_positions.insert(id, position);
            }
            for (at, wire) in wires {
                suite.wires.insert(at, wire);
            }
            Ok(None)
        }
    }
}

pub(crate) fn put_back_node(suite: &mut Suite, id: DeviceId, old: Option<Removed>) {
    if let Some(at) = suite.nodes.iter().position(|known| known.id == id) {
        suite.nodes.remove(at);
        suite.node_positions.remove(&id);
        suite.wires.retain(|wire| !touches(wire, id));
    }
    if let Some((at, node, position, wires)) = old {
        suite.nodes.insert(at.min(suite.nodes.len()), node);
        if let Some(position) = position {
            suite.node_positions.insert(id, position);
        }
        for (at, wire) in wires {
            suite.wires.insert(at.min(suite.wires.len()), wire);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::End;
    use crate::{ModuleKind, PanelId, ParamKey, WireId};

    fn plain(id: u64) -> Device {
        Device {
            id: DeviceId(id),
            kind: ModuleKind::new("osc").unwrap(),
            module_version: 1,
            enabled: true,
            assets: Default::default(),
            params: Default::default(),
            def: 0,
            inner: None,
        }
    }

    fn wire_between(id: u64, from: u64, to: u64) -> Wire {
        let end = |node: u64| End {
            node: Some(DeviceId(node)),
            key: ParamKey::new("k").unwrap(),
        };
        Wire {
            id: WireId(id),
            from: end(from),
            to: end(to),
            amount: 0.5,
        }
    }

    #[test]
    fn a_slot_swap_follows_the_naive_model_and_putting_the_old_item_back_undoes_it() {
        let wrong = || Error::InvariantViolation(InvariantViolation::SuiteKey);
        let missing = || Error::MissingPanel(PanelId(0));
        for start in [vec![], vec![7_u32], vec![1, 2, 3], vec![4, 5, 6, 7, 8]] {
            for id in 0..9_u32 {
                for index in 0..=start.len() + 1 {
                    for item in [None, Some(id), Some(id + 100)] {
                        let mut items = start.clone();
                        let is = |known: &u32| *known == id;
                        let label = format!("{start:?} {id} {index} {item:?}");
                        match swap_slot(&mut items, is, index, item, wrong(), missing()) {
                            Ok(old) => {
                                let mut naive = start.clone();
                                naive.retain(|known| *known != id);
                                if let Some(new) = item {
                                    naive.insert(index, new);
                                }
                                assert_eq!(items, naive, "{label}");
                                assert_eq!(old.is_some(), start.contains(&id), "{label}");
                                put_back(&mut items, is, old);
                                assert_eq!(items, start, "{label}");
                            }
                            Err(_) => assert_eq!(items, start, "{label}"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_node_swap_is_atomic_and_putting_the_old_node_back_undoes_it() {
        let original = Suite {
            nodes: vec![plain(1), plain(2), plain(3)],
            node_positions: [(DeviceId(2), NodePosition::new(12.0, -9.0).unwrap())].into(),
            wires: vec![
                wire_between(10, 1, 2),
                wire_between(11, 3, 3),
                wire_between(12, 2, 3),
                wire_between(13, 1, 1),
            ],
            ..Suite::default()
        };
        for id in [1, 2, 3].map(DeviceId) {
            let mut work = original.clone();
            let removed = swap_node(&mut work, id, 0, None, None, Vec::new()).unwrap();
            let without = work.clone();
            assert!(work.nodes.iter().all(|node| node.id != id));
            assert_eq!(work.node_position(id), None);
            assert!(work.wires.iter().all(|wire| !touches(wire, id)));
            put_back_node(&mut work, id, removed.clone());
            assert_eq!(work, original);

            let (at, node, position, wires) = removed.unwrap();
            let mut again = original.clone();
            let duplicate = swap_node(
                &mut again,
                id,
                at,
                Some(node.clone()),
                position,
                wires.clone(),
            );
            assert!(matches!(duplicate, Err(Error::DuplicateId { .. })));
            assert_eq!(again, original);

            let stray = vec![(0, wire_between(99, 8, 9))];
            let far = vec![(99, wires[0].1.clone())];
            for (index, extra) in [(99, wires.clone()), (at, stray), (at, far)] {
                let mut bad = without.clone();
                assert!(
                    swap_node(&mut bad, id, index, Some(node.clone()), position, extra).is_err()
                );
                assert_eq!(bad, without);
            }

            let mut inserted = without.clone();
            let put = swap_node(&mut inserted, id, at, Some(node), position, wires).unwrap();
            assert!(put.is_none());
            assert_eq!(inserted, original);
            put_back_node(&mut inserted, id, None);
            assert_eq!(inserted, without);
        }
    }
}
