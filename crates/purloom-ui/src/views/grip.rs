use super::ControlPhase;
use crate::Response;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held<K> {
    key: K,
    last: f32,
    reset: bool,
}

pub fn grip_steps<K: Copy + PartialEq>(
    held: &mut Option<Held<K>>,
    key: K,
    current: f32,
    reply: &Response,
) -> Vec<(ControlPhase, f32)> {
    let mut out = Vec::new();
    if let Some(grip) = held.filter(|grip| grip.key == key) {
        let end = reply.changed.unwrap_or(grip.last);
        if reply.drag_cancelled || (!reply.active && !reply.drag_started && !reply.drag_ended) {
            if !grip.reset {
                out.push((ControlPhase::Cancel, grip.last));
            }
            *held = None;
        } else if reply.drag_ended {
            if !grip.reset {
                out.push((ControlPhase::End, end));
            }
            *held = None;
        } else if let Some(value) = reply.changed.filter(|_| !grip.reset) {
            *held = Some(Held {
                last: value,
                ..grip
            });
            out.push((ControlPhase::Update, value));
        }
        return out;
    }
    if held.is_some() {
        return out;
    }
    if reply.drag_started {
        if reply.double_clicked {
            if let Some(value) = reply.changed {
                out.push((ControlPhase::Instant, value));
            }
            if reply.active && !reply.drag_ended {
                *held = Some(Held {
                    key,
                    last: current,
                    reset: true,
                });
            }
            return out;
        }
        out.push((ControlPhase::Begin, current));
        if reply.drag_cancelled {
            out.push((ControlPhase::Cancel, current));
        } else if reply.drag_ended && !reply.active {
            out.push((ControlPhase::End, reply.changed.unwrap_or(current)));
        } else {
            if let Some(value) = reply.changed {
                out.push((ControlPhase::Update, value));
            }
            *held = Some(Held {
                key,
                last: reply.changed.unwrap_or(current),
                reset: false,
            });
        }
        return out;
    }
    if let Some(value) = reply.changed {
        out.push((ControlPhase::Instant, value));
    }
    out
}
