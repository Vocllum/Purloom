use purloom_core::{Command, DeviceId, End, Project, Wire, WireId};
use purloom_devices::WireError;
use purloom_engine::{check_connection, GraphDiag};

use crate::device_params::registry;

fn pin(owner: DeviceId, end: &End) -> String {
    format!("#{} {}", end.node.unwrap_or(owner).0, end.key)
}

fn check(
    project: &Project,
    owner: DeviceId,
    from: &End,
    to: &End,
    amount: f64,
) -> Result<(), String> {
    let wire = Wire {
        id: WireId(project.next_id()),
        from: from.clone(),
        to: to.clone(),
        amount,
    };
    check_connection(project, registry(), owner, &wire).map_err(|diag| {
        let reason = match diag {
            GraphDiag::UnknownKey { node, key } => {
                format!("node #{node} has an unknown port {key:?}")
            }
            GraphDiag::BadWire { error, .. } => match error {
                WireError::Direction => "the signal must go from an output to an input",
                WireError::Domain => "the signal domains do not match",
                WireError::Channels => "the channel counts do not support this conversion",
                WireError::UnknownPort => "the route has an unknown port",
            }
            .to_owned(),
            GraphDiag::Cycle(_) => "the connection would create a cycle".to_owned(),
            GraphDiag::FanIn { key, .. } => {
                format!("input {key:?} has reached its connection limit")
            }
            GraphDiag::TooLarge(reason) => {
                format!("the graph exceeds the engine limit for {reason}")
            }
            other => format!("the engine reported {other:?}"),
        };
        format!(
            "Cannot connect {} → {} because {reason}",
            pin(owner, from),
            pin(owner, to)
        )
    })
}

fn has_connection(command: &Command) -> bool {
    match command {
        Command::Connect { .. } => true,
        Command::Batch(commands) => commands.iter().any(has_connection),
        _ => false,
    }
}

fn check_batch(project: &mut Project, command: &Command) -> Result<(), String> {
    match command {
        Command::Batch(commands) if commands.iter().any(has_connection) => {
            return commands
                .iter()
                .try_for_each(|command| check_batch(project, command));
        }
        Command::Connect {
            owner,
            from,
            to,
            amount,
        } => check(project, *owner, from, to, *amount)?,
        _ => {}
    }
    project
        .apply(command.clone())
        .map(drop)
        .map_err(|error| error.to_string())
}

pub(super) fn check_connections(project: &Project, command: &Command) -> Result<(), String> {
    match command {
        Command::Connect {
            owner,
            from,
            to,
            amount,
        } => check(project, *owner, from, to, *amount),
        Command::Batch(commands) if commands.iter().any(has_connection) => {
            check_batch(&mut project.snapshot(), command)
        }
        _ => Ok(()),
    }
}
