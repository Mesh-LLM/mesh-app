//! Advanced changes, checked before the running engine is touched.
use crate::panel_ipc::Action;
use crate::settings::Settings;
use std::time::Duration;

/// Whether something on this computer already answers on `port`.
pub fn port_taken(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(100),
    )
    .is_ok()
}

/// The settings `action` leads to; `None` when there is nothing to change.
/// An error here means the engine keeps running as it was.
pub fn apply(
    current: &Settings,
    action: &Action,
    memory_choices: &[u16],
) -> Result<Option<Settings>, String> {
    let mut next = current.clone();
    match *action {
        Action::SetMemoryLimit(limit) if limit.is_none_or(|gb| memory_choices.contains(&gb)) => {
            next.memory_limit_gb = limit;
        }
        Action::SetShowHost(show) => next.show_host = show,
        Action::SetPorts { api, console } => {
            (next.api_port, next.console_port) = (api, console);
            next.validate()?;
            let ours = [current.api_port, current.console_port];
            if let Some(port) = [api, console]
                .into_iter()
                .find(|p| !ours.contains(p) && port_taken(*p))
            {
                return Err(format!("Port {port} is already in use. Nothing changed."));
            }
        }
        _ => {}
    }
    Ok((next != *current).then_some(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_and_offered_changes_go_through() {
        let now = Settings::default();
        let run = |action| apply(&now, &action, &[8]);
        let memory = |gb| run(Action::SetMemoryLimit(gb)).unwrap();
        assert_eq!(memory(Some(7)), None);
        assert_eq!(memory(None), None);
        assert_eq!(memory(Some(8)).unwrap().memory_limit_gb, Some(8));
        assert_eq!(run(Action::SetShowHost(true)), Ok(None));
        let hidden = run(Action::SetShowHost(false)).unwrap().unwrap();
        assert!(!hidden.show_host);
        assert_eq!(hidden.api_port, now.api_port);
    }

    #[test]
    fn a_bad_or_busy_port_changes_nothing() {
        // A listener of our own, so the test never depends on this machine.
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let now = Settings {
            api_port: port,
            console_port: if port == 1 { 2 } else { 1 },
            ..Default::default()
        };
        let ports =
            |from: &Settings, api, console| apply(from, &Action::SetPorts { api, console }, &[]);
        assert!(ports(&now, 0, 4242).is_err());
        assert!(ports(&now, 4242, 4242).is_err());
        // Our own engine answers on its ports: swapping them is allowed.
        let swapped = ports(&now, now.console_port, port).unwrap().unwrap();
        assert_eq!(swapped.console_port, port);
        // Somebody else's port is not.
        let other = Settings::default();
        let refused = ports(&other, port, other.console_port).unwrap_err();
        assert!(refused.contains("already in use"), "{refused}");
    }
}
