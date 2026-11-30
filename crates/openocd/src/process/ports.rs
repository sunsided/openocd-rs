//! Port settings of a session and the log lines that report ports.

use std::fmt;

/// The text that OpenOCD writes before the port number of an open port.
const LISTENING: &str = "Listening on port ";

/// The text that OpenOCD writes before the name of an interface that it could not bind.
const BIND_FAILURE: &str = "couldn't bind ";

/// One of the TCP interfaces of an OpenOCD instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Service {
    /// The Tcl-RPC interface for programs.
    Tcl,
    /// The interface for GDB. OpenOCD opens it only when a target exists.
    Gdb,
    /// The Telnet interface for persons.
    Telnet,
}

impl Service {
    /// Returns the name that OpenOCD uses for the interface in commands and in its log.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Tcl => "tcl",
            Self::Gdb => "gdb",
            Self::Telnet => "telnet",
        }
    }

    /// Finds the interface with the name that OpenOCD uses in its log.
    fn from_name(name: &str) -> Option<Self> {
        [Self::Tcl, Self::Gdb, Self::Telnet]
            .into_iter()
            .find(|service| service.name() == name)
    }
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The port setting of the GDB interface or of the Telnet interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Port {
    /// OpenOCD does not open the interface. This is the default.
    #[default]
    Disabled,
    /// The operating system selects a free port.
    Any,
    /// OpenOCD uses this port. The value `0` has the same effect as [`Port::Any`].
    Fixed(u16),
}

impl fmt::Display for Port {
    /// Writes the argument of the OpenOCD port command.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str("disabled"),
            Self::Any => f.write_str("0"),
            Self::Fixed(port) => write!(f, "{port}"),
        }
    }
}

/// The ports that an OpenOCD instance reported in its log.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Ports {
    /// The Tcl port. `None` until OpenOCD reports it.
    pub(super) tcl: Option<u16>,
    /// The GDB port. `None` until OpenOCD reports it.
    pub(super) gdb: Option<u16>,
    /// The Telnet port. `None` until OpenOCD reports it.
    pub(super) telnet: Option<u16>,
}

impl Ports {
    /// Stores the port of one interface.
    pub(super) fn set(&mut self, service: Service, port: u16) {
        match service {
            Service::Tcl => self.tcl = Some(port),
            Service::Gdb => self.gdb = Some(port),
            Service::Telnet => self.telnet = Some(port),
        }
    }
}

/// Reads the interface and the port from a line `Listening on port N for X connections`.
///
/// The text can be at any position in the line: a high debug level puts the source
/// location in front of it.
pub(super) fn parse_listening(line: &str) -> Option<(Service, u16)> {
    let (_, rest) = line.split_once(LISTENING)?;
    let (port, rest) = rest.split_once(" for ")?;
    let (name, _) = rest.split_once(" connections")?;

    Some((Service::from_name(name)?, port.parse().ok()?))
}

/// Reads the interface and the port from a line `couldn't bind X to socket on port N: ...`.
pub(super) fn parse_bind_failure(line: &str) -> Option<(Service, u16)> {
    let (_, rest) = line.split_once(BIND_FAILURE)?;
    let (name, rest) = rest.split_once(" to socket on port ")?;
    let (port, _) = rest.split_once(':')?;

    Some((Service::from_name(name)?, port.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The port line is found at the usual debug level and at a high debug level.
    #[test]
    fn listening_line() {
        assert_eq!(
            parse_listening("Info : Listening on port 43755 for tcl connections"),
            Some((Service::Tcl, 43755))
        );
        assert_eq!(
            parse_listening(
                "Info : 18 2 server.c:297 add_service(): Listening on port 3333 for gdb connections"
            ),
            Some((Service::Gdb, 3333))
        );
        assert_eq!(
            parse_listening("Info : Listening on port 4444 for telnet connections"),
            Some((Service::Telnet, 4444))
        );
    }

    /// Other lines and malformed port lines give no port.
    #[test]
    fn no_listening_line() {
        assert_eq!(parse_listening("Info : tcl server disabled"), None);
        assert_eq!(
            parse_listening("Info : Listening on port 99999 for tcl connections"),
            None
        );
        assert_eq!(
            parse_listening("Info : Listening on port 1 for pipe connections"),
            None
        );
        assert_eq!(parse_listening("Listening on port 1 for tcl"), None);
    }

    /// The bind failure line gives the interface and the port.
    #[test]
    fn bind_failure_line() {
        let line = "Error: couldn't bind tcl to socket on port 46700: Address already in use";

        assert_eq!(parse_bind_failure(line), Some((Service::Tcl, 46700)));
        assert_eq!(parse_bind_failure("Error: couldn't bind tcl"), None);
    }

    /// The port commands get the text that OpenOCD expects.
    #[test]
    fn port_arguments() {
        assert_eq!(Port::Disabled.to_string(), "disabled");
        assert_eq!(Port::Any.to_string(), "0");
        assert_eq!(Port::Fixed(3333).to_string(), "3333");
        assert_eq!(Service::Telnet.to_string(), "telnet");
    }
}
