//! SWO output: the writes of the firmware to ITM stimulus ports as DAP `output` events.
//!
//! The debug adapter opens a notification connection with trace data (`tcl_notifications
//! on; tcl_trace on`) first, so that no data is lost. Then it sets up the TPIU of OpenOCD
//! for SWO in UART mode with `-output -` (`Client::swo_start`) and turns on the
//! configured stimulus ports (`itm port <n> on`). OpenOCD then sends the bytes of the
//! adapter as `target_trace` notifications. A thread reads them, decodes the ITM packets
//! (`openocd::itm::ItmDecoder`) and sends the text of each port to the queue.
//!
//! The end of the debug run disables the TPIU (`<tpiu> disable`), also for an attached
//! OpenOCD instance.
//!
//! The trace clock must be the clock of the running firmware. The debug adapter cannot
//! check it: with a wrong clock, the adapter receives no bytes or wrong bytes.

use std::collections::BTreeMap;
use std::thread;

use ::async_net::TcpStream;
use async_channel::Sender;
use futures_lite::future;
use openocd::itm::{ItmDecoder, PORTS, StimulusWrite};
use openocd::tcl::{Notification, Notifications};
use serde_json::json;

use super::DebugAdapter;
use super::rtt::Utf8Decoder;
use crate::dap::Input;
use crate::dap::config::{Swo, SwoPort};
use crate::failure::{Failure, Kind};

impl DebugAdapter<'_> {
    /// Sets up SWO in the OpenOCD instance of the debug run and starts the reader thread.
    ///
    /// SWO is an addition to the debug run: a failure does not fail `launch` or `attach`.
    /// The reason goes to the debug console after the response.
    pub(super) async fn start_swo(&mut self, swo: &Swo) {
        if let Err(failure) = self.setup_swo(swo).await {
            let text = format!("SWO: {}\n", failure.message);
            self.defer("output", json!({ "category": "console", "output": text }));
        }
    }

    /// Sets up SWO and starts the reader thread.
    ///
    /// # Errors
    ///
    /// A [`Failure`] for a port of 32 or more, a TPIU name that is not one plain word,
    /// without an OpenOCD instance, without one TPIU to select, or when a command or the
    /// thread fails.
    async fn setup_swo(&mut self, swo: &Swo) -> Result<(), Failure> {
        let ports = port_table(&swo.ports)?;
        let instance = self.instance.as_ref().ok_or_else(|| {
            Failure::new(Kind::Usage, "swo needs an OpenOCD instance with a Tcl port")
        })?;
        let mut client = instance.client().await?;

        let tpiu = match &swo.tpiu {
            Some(name) => name.clone(),
            None => only_tpiu(client.tpiu_names().await?)?,
        };
        check_name(&tpiu)?;

        // The subscription comes first, so that the first bytes are not lost.
        let notifications = instance.notifications(true).await?;

        // The same command text as `Client::swo_stop` sends.
        instance.at_close(format!("\"{tpiu}\" disable"));
        client
            .swo_start(&tpiu, swo.trace_clock, swo.pin_frequency)
            .await?;

        for port in ports.keys() {
            client.itm_port(*port, true).await?;
        }

        let queue = self.queue.clone();
        thread::Builder::new()
            .name("swo".to_owned())
            .spawn(move || future::block_on(read_trace(notifications, ports, &queue)))?;

        Ok(())
    }
}

/// The text decoder and the category of each configured stimulus port.
type Ports = BTreeMap<u8, (String, Utf8Decoder)>;

/// Makes the table of the configured ports.
///
/// # Errors
///
/// A usage [`Failure`] for a port of 32 or more, or a port that comes twice.
fn port_table(ports: &[SwoPort]) -> Result<Ports, Failure> {
    let mut table = Ports::new();

    for port in ports {
        if port.port >= PORTS {
            return Err(Failure::new(
                Kind::Usage,
                format!("swo port {} is not 0 to 31", port.port),
            ));
        }

        if table
            .insert(port.port, (port.category.clone(), Utf8Decoder::default()))
            .is_some()
        {
            return Err(Failure::new(
                Kind::Usage,
                format!("swo port {} comes twice", port.port),
            ));
        }
    }

    Ok(table)
}

/// Returns the only name of `names`.
///
/// # Errors
///
/// A usage [`Failure`] when there is no name or more than one.
fn only_tpiu(names: Vec<String>) -> Result<String, Failure> {
    let mut names = names.into_iter();

    match (names.next(), names.next()) {
        (Some(name), None) => Ok(name),
        (None, _) => Err(Failure::new(
            Kind::Usage,
            "OpenOCD has no TPIU (`tpiu names` is empty); the config script must make one",
        )),
        (Some(first), Some(second)) => Err(Failure::new(
            Kind::Usage,
            format!(
                "OpenOCD has more than one TPIU ({first}, {second}, ...); select one with tpiu"
            ),
        )),
    }
}

/// Checks that `name` is one plain word: letters, digits, `.`, `_`, `-` and `:`. The name
/// goes into the command text of the end of the debug run.
///
/// # Errors
///
/// A usage [`Failure`] for another name.
fn check_name(name: &str) -> Result<(), Failure> {
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-:".contains(character));

    if plain {
        Ok(())
    } else {
        Err(Failure::new(
            Kind::Usage,
            format!("swo tpiu {name:?} is not a plain name"),
        ))
    }
}

/// Reads the trace notifications until the connection ends and sends the text of each
/// configured port to `queue`.
async fn read_trace(
    mut notifications: Notifications<TcpStream>,
    mut ports: Ports,
    queue: &Sender<Input>,
) {
    let mut decoder = ItmDecoder::new();
    let mut writes = Vec::new();

    while let Ok(Some(notification)) = notifications.next().await {
        let Notification::Trace(bytes) = notification else {
            continue;
        };

        writes.clear();
        decoder.push(&bytes, &mut writes);

        for (category, text) in texts(&writes, &mut ports) {
            if queue.send(Input::Output { category, text }).await.is_err() {
                return;
            }
        }
    }

    for (category, decoder) in ports.values_mut() {
        let rest = decoder.finish();

        if !rest.is_empty() {
            // The debug adapter can be gone already.
            drop(
                queue
                    .send(Input::Output {
                        category: category.clone(),
                        text: rest,
                    })
                    .await,
            );
        }
    }
}

/// Returns the text of `writes` for each configured port, as `(category, text)`, in the
/// sequence of the first write of each port. Writes to other ports are dropped.
fn texts(writes: &[StimulusWrite], ports: &mut Ports) -> Vec<(String, String)> {
    let mut texts: Vec<(u8, String)> = Vec::new();

    for write in writes {
        let Some((_, decoder)) = ports.get_mut(&write.port()) else {
            continue;
        };
        let text = decoder.decode(write.data());

        match texts.iter_mut().find(|(port, _)| *port == write.port()) {
            Some((_, all)) => all.push_str(&text),
            None => texts.push((write.port(), text)),
        }
    }

    texts
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .filter_map(|(port, text)| Some((ports.get(&port)?.0.clone(), text)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes the table of ports 0 (`stdout`) and 1 (`itm1`).
    fn two_ports() -> Ports {
        port_table(&[
            SwoPort {
                port: 0,
                category: "stdout".to_owned(),
            },
            SwoPort {
                port: 1,
                category: "itm1".to_owned(),
            },
        ])
        .unwrap()
    }

    /// The writes of each port become one text; other ports are dropped, and a character
    /// whose bytes come in two pushes stays whole.
    #[test]
    fn writes_become_texts() {
        let mut ports = two_ports();
        let write = |port, data: &[u8]| StimulusWrite::new(port, data).unwrap();

        let first = texts(
            &[
                write(1, b"a"),
                write(0, b"hi"),
                write(5, b"x"),
                write(1, b"b"),
                write(0, &[0xE2, 0x82]),
            ],
            &mut ports,
        );
        let second = texts(&[write(0, &[0xAC]), write(0, b"\n")], &mut ports);

        assert_eq!(
            first,
            [
                ("itm1".to_owned(), "ab".to_owned()),
                ("stdout".to_owned(), "hi".to_owned())
            ]
        );
        assert_eq!(second, [("stdout".to_owned(), "€\n".to_owned())]);
    }

    /// Ports out of range and ports that come twice are refused.
    #[test]
    fn port_table_checks() {
        let port = |port| SwoPort {
            port,
            category: "stdout".to_owned(),
        };

        assert!(port_table(&[port(32)]).is_err(), "port 32");
        assert!(port_table(&[port(3), port(3)]).is_err(), "port 3 twice");
        assert_eq!(port_table(&[port(31)]).unwrap().len(), 1);
    }

    /// The TPIU name is one plain word, and the only TPIU is selected.
    #[test]
    fn tpiu_names() {
        assert!(check_name("stm32f3x.tpiu").is_ok(), "plain name");
        assert!(check_name("").is_err(), "empty name");
        assert!(check_name("a b").is_err(), "space");
        assert!(check_name("x;shutdown").is_err(), "semicolon");
        assert_eq!(only_tpiu(vec!["t".to_owned()]).unwrap(), "t");
        assert!(only_tpiu(Vec::new()).is_err(), "no TPIU");
        assert!(
            only_tpiu(vec!["a".to_owned(), "b".to_owned()]).is_err(),
            "two TPIUs"
        );
    }
}
