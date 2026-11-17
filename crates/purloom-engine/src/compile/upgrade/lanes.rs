use std::collections::BTreeMap;

use purloom_core::{Addr, Command, DeviceId, Error, Project, Target};

use super::suite::KeyMap;
use super::{Dropped, Planned};

fn leaf_of(project: &Project, addr: &Addr) -> Option<Addr> {
    let leaf = project.resolve(addr)?;
    let device = project.device(leaf.device)?;
    device.inner.is_none().then_some(leaf)
}

pub(super) fn follow(
    project: &Project,
    keys: &BTreeMap<DeviceId, KeyMap<'_>>,
    mut planned: Planned,
) -> Result<Planned, Error> {
    let mut commands = Vec::new();
    for lane in project.lanes().values() {
        let Target::Param(addr) = &lane.target else {
            continue;
        };
        let Some(leaf) = leaf_of(project, addr) else {
            continue;
        };
        let Some(map) = keys.get(&leaf.device) else {
            continue;
        };
        let direct = leaf.device == addr.device;
        let Some((key, points, clamped)) = map.lane(&leaf.key, lane.points())? else {
            if direct {
                planned.dropped.push(Dropped::Lane {
                    lane: lane.id,
                    device: addr.device,
                    key: addr.key.clone(),
                });
            }
            continue;
        };
        let now = if direct { key } else { addr.key.clone() };
        if clamped {
            planned.dropped.push(Dropped::LaneClamped {
                lane: lane.id,
                device: addr.device,
                key: now.clone(),
            });
        }
        if now != addr.key {
            commands.push(Command::RetargetLane {
                id: lane.id,
                target: Target::Param(Addr {
                    device: addr.device,
                    key: now,
                }),
            });
        }
        if points != lane.points() {
            commands.push(Command::EditLane {
                id: lane.id,
                remove: 0..lane.points().len(),
                insert: points,
            });
        }
    }
    if !commands.is_empty() {
        let batch = std::iter::once(planned.command).chain(commands);
        planned.command = Command::Batch(batch.collect());
    }
    Ok(planned)
}
