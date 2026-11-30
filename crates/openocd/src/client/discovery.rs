//! Discovery: what the OpenOCD instance offers.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::parse::field;
use super::quote::word;
use super::{Client, Error};
use crate::tcl::{parse_dict, parse_list};

/// One server of the OpenOCD instance, from [`Client::services`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunningService {
    /// The name of the server, for example `tcl`, `telnet`, `gdb` or `rtt`.
    pub name: String,

    /// The port as OpenOCD gives it.
    ///
    /// This is a TCP port number for a TCP server. From the source, it can also be the
    /// path of a named pipe or the text `pipe`.
    pub port: String,
}

impl RunningService {
    /// Returns the TCP port number, or `None` when [`RunningService::port`] is not a number.
    #[must_use]
    pub fn tcp_port(&self) -> Option<u16> {
        self.port.parse().ok()
    }
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Lists the adapter drivers that this build of OpenOCD has.
    ///
    /// Sends `adapter list`. OpenOCD 0.12.0 has no command that gives this list in a form
    /// for programs. The reply is text for persons. Observed on OpenOCD 0.12.0, and the
    /// same as `handle_adapter_list_command` in `src/jtag/adapter.c`: one headline that
    /// ends with a colon, then one line `<number>: <name>` for each driver.
    ///
    /// ```text
    /// The following debug adapters are available:
    /// 1: parport
    /// 2: dummy
    /// ```
    ///
    /// Upstream master (since commit `da50873d5`, 2025-05-01) and the Espressif fork
    /// `v0.12.0-esp32-20260831` have no headline and give the transports of each driver,
    /// one line `<name> { <transport> ... }` for each driver. Observed:
    ///
    /// ```text
    /// cmsis-dap      { jtag swd }
    /// dummy          { jtag }
    /// ```
    ///
    /// The method accepts both formats and returns the names only.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when the reply has another format. See [`Error`] for
    /// the other errors.
    pub async fn adapter_drivers(&mut self) -> Result<Vec<String>, Error> {
        let command = "adapter list";
        let reply = self.run(command).await?;

        parse_lines(&reply, numbered_name)
            .or_else(|| parse_driver_rows(&reply))
            .ok_or_else(|| Error::unexpected(command, &reply))
    }

    /// Returns the name of the adapter driver that the OpenOCD instance uses.
    ///
    /// Sends `adapter name`. Observed on OpenOCD 0.12.0: `dummy`.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn adapter_name(&mut self) -> Result<String, Error> {
        let reply = self.run("adapter name").await?;

        Ok(reply.trim().to_owned())
    }

    /// Lists the transports that this build of OpenOCD has.
    ///
    /// Sends `transport list`. OpenOCD 0.12.0 has no command that gives this list in a
    /// form for programs. The reply is text for persons. Observed on OpenOCD 0.12.0, and
    /// the same as `handle_transport_list` in `src/transport/transport.c`: one headline
    /// that ends with a colon, then one line with a tab and the name for each transport.
    ///
    /// ```text
    /// The following transports are available:
    ///     jtag
    ///     swd
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when the reply has another format. See [`Error`] for
    /// the other errors.
    pub async fn transports(&mut self) -> Result<Vec<String>, Error> {
        let command = "transport list";
        let reply = self.run(command).await?;

        parse_lines(&reply, single_name).ok_or_else(|| Error::unexpected(command, &reply))
    }

    /// Returns the name of the transport that the OpenOCD instance uses.
    ///
    /// Sends `transport select` without an argument. Observed on OpenOCD 0.12.0: `jtag`.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn transport(&mut self) -> Result<String, Error> {
        let reply = self.run("transport select").await?;

        Ok(reply.trim().to_owned())
    }

    /// Lists the servers that the OpenOCD instance runs, for example the Tcl, telnet, GDB
    /// and RTT servers.
    ///
    /// Sends `services`. Upstream added the command after 0.12.0 (commit `43441cd83`,
    /// 2026-07-25, `handle_services_command` in `src/server/server.c`). The reply is a Tcl
    /// list of dicts. Observed on upstream master and on the Espressif fork
    /// `v0.12.0-esp32-20260831`:
    ///
    /// ```text
    /// {
    ///     name tcl
    ///     port 6666
    /// }
    /// {
    ///     name telnet
    ///     port 4444
    /// }
    /// ```
    ///
    /// From the source: a server can add more keys. The method ignores them.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance does not have `services`, for
    ///   example OpenOCD 0.12.0. Nothing is sent then.
    /// - [`Error::UnexpectedReply`] when the reply is not a list of dicts with the keys
    ///   `name` and `port`.
    /// - See [`Error`] for the other errors.
    pub async fn services(&mut self) -> Result<Vec<RunningService>, Error> {
        self.require(|capabilities| capabilities.services, "services")
            .await?;

        let command = "services";
        let reply = self.run(command).await?;

        parse_services(&reply).ok_or_else(|| Error::unexpected(command, &reply))
    }

    /// Asks OpenOCD where it finds a config script.
    ///
    /// Sends `ocd_find <name>`. OpenOCD looks in its search directories and returns the
    /// path that it would read. Observed on OpenOCD 0.12.0:
    /// `/usr/bin/../share/openocd/scripts/target/stm32f1x.cfg` for the name
    /// `target/stm32f1x.cfg`. The path is a path on the host of the OpenOCD instance.
    ///
    /// # Errors
    ///
    /// - [`Error::NoDetail`] with the code `1` (OpenOCD 0.12.0) or `-603` (upstream master,
    ///   the Espressif fork) when OpenOCD does not find the script.
    ///   Observed.
    /// - [`Error::InvalidArgument`] when the name contains the byte `0x00` or `0x1a`.
    /// - See [`Error`] for the other errors.
    pub async fn find_script(&mut self, name: &str) -> Result<String, Error> {
        let command = format!("ocd_find {}", word(name)?);
        let reply = self.run(&command).await?;

        Ok(reply.trim().to_owned())
    }
}

/// Reads a reply of one headline and one name on each subsequent line.
///
/// The headline must end with a colon. `name` gets each subsequent line without the space
/// around it and returns the name in it. Empty lines are ignored. Returns `None` when the
/// headline is absent or `name` refuses a line.
fn parse_lines(reply: &str, name: fn(&str) -> Option<&str>) -> Option<Vec<String>> {
    let mut lines = reply.lines().map(str::trim).filter(|line| !line.is_empty());

    if !lines.next()?.ends_with(':') {
        return None;
    }

    lines.map(|line| name(line).map(str::to_owned)).collect()
}

/// Reads the reply of `services`: a list of dicts with the keys `name` and `port`.
fn parse_services(reply: &str) -> Option<Vec<RunningService>> {
    parse_list(reply)
        .ok()?
        .iter()
        .map(|entry| parse_service(entry))
        .collect()
}

/// Reads one entry of `services`. Keys other than `name` and `port` are ignored.
fn parse_service(entry: &str) -> Option<RunningService> {
    let pairs = parse_dict(entry).ok()?;

    Some(RunningService {
        name: field(&pairs, "name")?.to_owned(),
        port: field(&pairs, "port")?.to_owned(),
    })
}

/// Reads the newer reply of `adapter list`: one line `<name> { <transport> ... }` for each
/// driver, without a headline.
///
/// Returns `None` when the reply is empty or a line has another format.
fn parse_driver_rows(reply: &str) -> Option<Vec<String>> {
    let names: Vec<String> = reply
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(driver_row)
        .collect::<Option<_>>()?;

    (!names.is_empty()).then_some(names)
}

/// Reads a line `<name> { <transport> ... }` and returns the name.
fn driver_row(line: &str) -> Option<String> {
    let (name, transports) = line.split_once(char::is_whitespace)?;
    let transports = transports.trim_start();

    (transports.starts_with('{') && transports.ends_with('}')).then(|| name.to_owned())
}

/// Reads a line `<number>: <name>` and returns the name.
fn numbered_name(line: &str) -> Option<&str> {
    let (number, name) = line.split_once(": ")?;

    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    single_name(name.trim())
}

/// Returns the line when it is one word, and `None` when it is empty or has a space.
fn single_name(line: &str) -> Option<&str> {
    (!line.is_empty() && !line.contains(char::is_whitespace)).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{all, assert_sent, block_on, none, scripted};
    use super::*;

    /// The start of the reply of OpenOCD 0.12.0 to `adapter list`, as observed.
    const ADAPTER_LIST: &str = "0 The following debug adapters are available:\n\
                                1: parport\n2: dummy\n3: ftdi\n10: usbprog\n16: arm-jtag-ew\n\
                                23: cmsis-dap\n26: st-link\n";

    /// The reply of OpenOCD 0.12.0 to `transport list`, as observed.
    const TRANSPORT_LIST: &str = "0 The following transports are available:\n\
                                  \tjtag\n\thla_jtag\n\thla_swd\n\tswim\n\tdapdirect_swd\n\
                                  \tdapdirect_jtag\n\tswd\n";

    /// The observed adapter list gives the driver names in order.
    #[test]
    fn adapter_drivers_from_text() {
        let mut client = scripted(
            None,
            &[
                ADAPTER_LIST,
                "0 The following debug adapters are available:\n",
            ],
        );

        assert_eq!(
            block_on(client.adapter_drivers()).unwrap(),
            [
                "parport",
                "dummy",
                "ftdi",
                "usbprog",
                "arm-jtag-ew",
                "cmsis-dap",
                "st-link"
            ]
        );
        assert_eq!(
            block_on(client.adapter_drivers()).unwrap(),
            Vec::<String>::new()
        );
        assert_sent(client, &["adapter list", "adapter list"]);
    }

    /// The observed adapter lists of upstream master and of the Espressif fork, which
    /// have no headline and give the transports of each driver.
    #[test]
    fn adapter_drivers_of_newer_variants() {
        let master = include_str!("fixtures/master/adapter_list.txt");
        let esp32 = include_str!("fixtures/esp32/adapter_list.txt");
        let mut client = scripted(None, &[&format!("0 {master}"), &format!("0 {esp32}")]);

        let drivers = block_on(client.adapter_drivers()).unwrap();
        assert_eq!(drivers.len(), master.lines().count());
        assert_eq!(drivers[0], "buspirate");
        assert!(drivers.iter().any(|name| name == "dummy"));

        let drivers = block_on(client.adapter_drivers()).unwrap();
        assert_eq!(drivers.len(), esp32.lines().count());
        assert!(drivers.iter().any(|name| name == "esp_usb_jtag"));
        assert!(drivers.iter().any(|name| name == "st-link"));

        assert_sent(client, &["adapter list", "adapter list"]);
    }

    /// Upstream master and the Espressif fork keep the format of the transport list, with
    /// fewer transports than 0.12.0.
    #[test]
    fn transports_of_newer_variants() {
        for fixture in [
            include_str!("fixtures/master/transport_list.txt"),
            include_str!("fixtures/esp32/transport_list.txt"),
        ] {
            let mut client = scripted(None, &[&format!("0 {fixture}")]);

            assert_eq!(
                block_on(client.transports()).unwrap(),
                ["jtag", "swd", "swim"]
            );
            assert_sent(client, &["transport list"]);
        }
    }

    /// The `services` reply of a real target is read: an Arduino Nano ESP32 (ESP32-S3)
    /// through its built-in USB-JTAG, Espressif fork `v0.12.0-esp32-20260831`. Its `gdb`
    /// entry has the extra key `target`.
    #[test]
    fn services_of_a_nano_esp32() {
        let fixture = include_str!("fixtures/esp32/services_nano_esp32.txt");
        let mut client = scripted(all(), &[&format!("0 {fixture}")]);

        let services = block_on(client.services()).unwrap();

        let found: Vec<_> = services
            .iter()
            .map(|service| (service.name.as_str(), service.tcp_port()))
            .collect();
        assert_eq!(found, [("tcl", Some(46920)), ("gdb", Some(3335))]);
    }

    /// The observed `services` replies give each server with its port.
    #[test]
    fn services_of_newer_variants() {
        for fixture in [
            include_str!("fixtures/master/services.txt"),
            include_str!("fixtures/esp32/services.txt"),
        ] {
            let mut client = scripted(all(), &[&format!("0 {fixture}")]);

            let services = block_on(client.services()).unwrap();

            let names: Vec<_> = services
                .iter()
                .map(|service| service.name.as_str())
                .collect();
            assert_eq!(names, ["tcl", "telnet"]);
            assert!(services.iter().all(|service| service.tcp_port().is_some()));
            assert_sent(client, &["services"]);
        }
    }

    /// A port that is not a number stays text. Extra keys are ignored. A dict without a
    /// port is refused.
    #[test]
    fn services_shapes() {
        let mut client = scripted(
            all(),
            &[
                "0 {name gdb port pipe target t.cpu} {name x port {/tmp/a b}}",
                "0 {name tcl}",
                "0 {name",
            ],
        );

        let services = block_on(client.services()).unwrap();
        assert_eq!(services[0].port, "pipe");
        assert_eq!(services[0].tcp_port(), None);
        assert_eq!(services[1].port, "/tmp/a b");

        for _ in 0..2 {
            assert!(matches!(
                block_on(client.services()),
                Err(Error::UnexpectedReply { command, .. }) if command == "services"
            ));
        }
        assert_sent(client, &["services", "services", "services"]);
    }

    /// Without the command, nothing is sent.
    #[test]
    fn services_need_the_command() {
        let mut client = scripted(none(), &[]);

        assert!(matches!(
            block_on(client.services()),
            Err(Error::Unsupported {
                command: "services"
            })
        ));
        assert_sent(client, &[]);
    }

    /// The observed transport list gives the transport names in order.
    #[test]
    fn transports_from_text() {
        let mut client = scripted(None, &[TRANSPORT_LIST]);

        assert_eq!(
            block_on(client.transports()).unwrap(),
            [
                "jtag",
                "hla_jtag",
                "hla_swd",
                "swim",
                "dapdirect_swd",
                "dapdirect_jtag",
                "swd"
            ]
        );
        assert_sent(client, &["transport list"]);
    }

    /// Text without the headline, or with a line in another format, is refused.
    #[test]
    fn lists_refuse_other_text() {
        for reply in [
            "0 ",
            "0 1: dummy\n",
            "0 Adapters:\ndummy\n",
            "0 Adapters:\nx: dummy\n",
            "0 Adapters:\n1: two words\n",
            "0 Adapters:\n1: \n",
            "0 dummy { jtag }\nftdi\n",
            "0 dummy {jtag\n",
        ] {
            let mut client = scripted(None, &[reply]);

            assert!(
                matches!(
                    block_on(client.adapter_drivers()),
                    Err(Error::UnexpectedReply { command, .. }) if command == "adapter list"
                ),
                "{reply:?}"
            );
            assert_sent(client, &["adapter list"]);
        }

        for reply in ["0 ", "0 jtag\n", "0 Transports:\n\ttwo words\n"] {
            let mut client = scripted(None, &[reply]);

            assert!(
                matches!(
                    block_on(client.transports()),
                    Err(Error::UnexpectedReply { command, .. }) if command == "transport list"
                ),
                "{reply:?}"
            );
            assert_sent(client, &["transport list"]);
        }
    }

    /// The observed replies for the active adapter and the active transport.
    #[test]
    fn active_adapter_and_transport() {
        let mut client = scripted(None, &["0 dummy", "0 jtag\n"]);

        assert_eq!(block_on(client.adapter_name()).unwrap(), "dummy");
        assert_eq!(block_on(client.transport()).unwrap(), "jtag");
        assert_sent(client, &["adapter name", "transport select"]);
    }

    /// The script name is a quoted word. The observed replies for a hit and for a miss.
    #[test]
    fn find_script_round_trip() {
        let mut client = scripted(
            None,
            &[
                "0 /usr/bin/../share/openocd/scripts/target/stm32f1x.cfg",
                "1 NONE ",
            ],
        );

        assert_eq!(
            block_on(client.find_script("target/stm32f1x.cfg")).unwrap(),
            "/usr/bin/../share/openocd/scripts/target/stm32f1x.cfg"
        );
        assert!(matches!(
            block_on(client.find_script("no such [file]; exit")),
            Err(Error::NoDetail { code: 1 })
        ));
        assert!(matches!(
            block_on(client.find_script("a\0")),
            Err(Error::InvalidArgument { .. })
        ));

        assert_sent(
            client,
            &[
                "ocd_find \"target/stm32f1x.cfg\"",
                r#"ocd_find "no such \[file\]; exit""#,
            ],
        );
    }
}
